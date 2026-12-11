//! Decide se uma perda de foco da janela deve ocultá-la ("clique fora").
//!
//! Princípio: um clique fora de verdade nunca entrega um botão pressionado à
//! nossa própria superfície. Então, se a janela perde o foco durante (ou logo
//! depois de) um botão pressionado nela, a causa é uma operação nossa — o
//! redimensionar pela borda (CSD) ou o mover pelo cabeçalho, que no Wayland
//! viram um "grab" do compositor e tiram o foco da janela — e ela não deve
//! fechar. O mesmo vale para uma perda de foco logo depois de a superfície
//! mudar de tamanho.
//!
//! O guarda fica "suspenso" depois de ignorar uma perda de foco e é zerado
//! quando a janela volta a ficar ativa (fim do grab: o mutter devolve o foco),
//! para que o próximo clique fora volte a ocultá-la.
//!
//! Além disso, enquanto o dono pede ([`FocusGuard::set_keep_open`]: diálogo de
//! detalhes aberto, seletor de arquivos aberto), nenhuma perda de foco oculta
//! a janela: o usuário pode estar arrastando imagens do gerenciador de
//! arquivos ou abrindo um visualizador.
//!
//! Lógica pura (sem GTK), para poder ser testada.

use std::time::{Duration, Instant};

/// Uma perda de foco até este tempo depois de um evento de botão (ou de uma
/// mudança de tamanho) ainda é atribuída à nossa própria operação.
pub const GRAB_GRACE: Duration = Duration::from_millis(250);

#[derive(Debug, Default)]
pub struct FocusGuard {
    /// Botão (ou toque) pressionado sobre a nossa janela e ainda não solto.
    pointer_down: bool,
    /// Último pressionar/soltar visto na nossa janela.
    last_pointer: Option<Instant>,
    /// Última mudança de tamanho da superfície.
    last_resize: Option<Instant>,
    /// Uma perda de foco foi ignorada; aguardando o foco voltar.
    suspended: bool,
    /// Pedido do dono: nenhuma perda de foco oculta a janela. Não é zerado
    /// por [`reset`](Self::reset) (não é histórico de eventos).
    keep_open: bool,
}

impl FocusGuard {
    pub fn pointer_pressed(&mut self, now: Instant) {
        self.pointer_down = true;
        self.last_pointer = Some(now);
    }

    pub fn pointer_released(&mut self, now: Instant) {
        self.pointer_down = false;
        self.last_pointer = Some(now);
    }

    /// Movimento do ponteiro sem nenhum botão pressionado: o soltar se perdeu
    /// (ficou com o compositor durante um grab), então o botão já não está
    /// pressionado.
    pub fn pointer_idle(&mut self) {
        self.pointer_down = false;
    }

    pub fn resized(&mut self, now: Instant) {
        self.last_resize = Some(now);
    }

    /// Enquanto `true`, [`focus_lost`](Self::focus_lost) nunca pede para ocultar.
    pub fn set_keep_open(&mut self, keep_open: bool) {
        self.keep_open = keep_open;
    }

    /// A janela visível deixou de ser ativa. `true` = ocultar (clique fora);
    /// `false` = foi o nosso próprio redimensionar/mover.
    pub fn focus_lost(&mut self, now: Instant) -> bool {
        if self.keep_open {
            return false;
        }
        let recent =
            |t: Option<Instant>| t.is_some_and(|t| now.saturating_duration_since(t) < GRAB_GRACE);
        if self.pointer_down || recent(self.last_pointer) || recent(self.last_resize) {
            self.suspended = true;
            false
        } else {
            true
        }
    }

    /// A janela voltou a ser ativa. Se uma perda de foco tinha sido ignorada,
    /// o grab acabou: zera tudo (inclusive um botão cujo soltar se perdeu).
    /// Caso contrário mantém o botão pressionado: clicar na borda de uma janela
    /// inativa primeiro a ativa e só depois começa o redimensionar.
    pub fn focus_gained(&mut self) {
        if self.suspended {
            self.reset();
        }
    }

    /// Janela ocultada/mostrada: nada do que veio antes importa mais.
    pub fn reset(&mut self) {
        *self = Self {
            keep_open: self.keep_open,
            ..Self::default()
        };
    }

    #[cfg(test)]
    fn is_suspended(&self) -> bool {
        self.suspended
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(base: Instant, n: u64) -> Instant {
        base + Duration::from_millis(n)
    }

    #[test]
    fn click_outside_hides() {
        let t0 = Instant::now();
        let mut g = FocusGuard::default();
        assert!(g.focus_lost(t0));
        assert!(!g.is_suspended());
    }

    #[test]
    fn click_inside_then_much_later_outside_hides() {
        let t0 = Instant::now();
        let mut g = FocusGuard::default();
        g.pointer_pressed(t0);
        g.pointer_released(ms(t0, 80));
        assert!(g.focus_lost(ms(t0, 5_000)));
    }

    #[test]
    fn resize_grab_does_not_hide_and_guard_clears() {
        let t0 = Instant::now();
        let mut g = FocusGuard::default();
        // Pressiona na borda; o compositor assume o ponteiro (soltar nunca chega).
        g.pointer_pressed(t0);
        assert!(!g.focus_lost(ms(t0, 30)));
        // Redimensionar demorado: mudanças de tamanho, nenhum evento de botão.
        g.resized(ms(t0, 2_000));
        // Fim do grab: o foco volta.
        g.focus_gained();
        assert!(!g.is_suspended());
        // Clique fora de verdade depois disso volta a ocultar.
        assert!(g.focus_lost(ms(t0, 10_000)));
    }

    #[test]
    fn long_grab_still_guarded_by_pointer_down() {
        let t0 = Instant::now();
        let mut g = FocusGuard::default();
        g.pointer_pressed(t0);
        // Começou a mover pelo cabeçalho só depois de um tempo segurando.
        assert!(!g.focus_lost(ms(t0, 3_000)));
    }

    #[test]
    fn focus_loss_right_after_release_is_ours() {
        let t0 = Instant::now();
        let mut g = FocusGuard::default();
        g.pointer_pressed(t0);
        g.pointer_released(ms(t0, 50));
        assert!(!g.focus_lost(ms(t0, 100)));
        g.focus_gained();
        assert!(g.focus_lost(ms(t0, 1_000)));
    }

    #[test]
    fn focus_loss_right_after_resize_is_ours() {
        let t0 = Instant::now();
        let mut g = FocusGuard::default();
        g.resized(t0);
        assert!(!g.focus_lost(ms(t0, 100)));
        g.focus_gained();
        assert!(g.focus_lost(ms(t0, 1_000)));
    }

    #[test]
    fn press_on_inactive_window_border_keeps_guard_through_activation() {
        let t0 = Instant::now();
        let mut g = FocusGuard::default();
        g.pointer_pressed(t0);
        // O clique ativa a janela...
        g.focus_gained();
        // ...e só então o redimensionar começa e tira o foco.
        assert!(!g.focus_lost(ms(t0, 1_000)));
        g.focus_gained();
        assert!(g.focus_lost(ms(t0, 9_000)));
    }

    #[test]
    fn lost_release_cleared_by_idle_motion() {
        let t0 = Instant::now();
        let mut g = FocusGuard::default();
        // Grab que não tirou o foco: o soltar some, mas o ponteiro volta a se
        // mover sobre a janela sem botões.
        g.pointer_pressed(t0);
        g.pointer_idle();
        assert!(g.focus_lost(ms(t0, 5_000)));
    }

    #[test]
    fn keep_open_blocks_hiding_until_cleared() {
        let t0 = Instant::now();
        let mut g = FocusGuard::default();
        g.set_keep_open(true);
        assert!(!g.focus_lost(t0));
        assert!(!g.focus_lost(ms(t0, 10_000)));
        // Não é um grab: não fica suspenso.
        assert!(!g.is_suspended());
        // Sobrevive ao reset (mostrar/ocultar), que só esquece eventos.
        g.reset();
        assert!(!g.focus_lost(ms(t0, 20_000)));
        // Diálogo fechado: a regra antiga volta a valer.
        g.set_keep_open(false);
        assert!(g.focus_lost(ms(t0, 30_000)));
    }

    #[test]
    fn keep_open_cleared_still_respects_recent_grab() {
        let t0 = Instant::now();
        let mut g = FocusGuard::default();
        g.set_keep_open(true);
        g.pointer_pressed(t0);
        g.set_keep_open(false);
        assert!(!g.focus_lost(ms(t0, 50)));
    }

    #[test]
    fn reset_forgets_everything() {
        let t0 = Instant::now();
        let mut g = FocusGuard::default();
        g.pointer_pressed(t0);
        g.resized(t0);
        assert!(!g.focus_lost(t0));
        g.reset();
        assert!(g.focus_lost(ms(t0, 1)));
    }
}

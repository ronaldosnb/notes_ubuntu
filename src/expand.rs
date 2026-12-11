//! Quando o texto de uma linha aparece inteiro ("expandido") ou recolhido a
//! uma linha com "…".
//!
//! Expande com o ponteiro sobre a linha (depois de um pequeno atraso de
//! intenção, para que varrer a lista com o mouse não faça as linhas pularem)
//! ou com o foco do teclado nela; nunca durante um arrastar. Recolhe na hora
//! quando o ponteiro sai (a menos que o foco do teclado continue nela).
//!
//! Lógica pura (sem GTK), para poder ser testada. Quem usa cuida do
//! temporizador: [`RowExpand::pointer_enter`] diz quando iniciá-lo,
//! [`RowExpand::hover_elapsed`] é chamado quando ele dispara e a saída do
//! ponteiro o cancela.

use std::time::Duration;

/// Atraso de intenção antes de expandir pelo ponteiro.
pub const HOVER_DELAY: Duration = Duration::from_millis(200);

/// Estado global que afeta todas as linhas.
#[derive(Clone, Copy, Debug, Default)]
pub struct ExpandCtx {
    /// Um arrastar (reordenar) está em andamento.
    pub dragging: bool,
    /// O usuário está navegando pelo teclado (a última entrada foi uma tecla);
    /// um foco "deixado" numa linha por um clique não a expande.
    pub keyboard: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowExpand {
    /// Ponteiro sobre a linha (ou um filho).
    hovered: bool,
    /// O atraso de intenção já passou com o ponteiro sobre a linha.
    hover_ready: bool,
    /// Foco do teclado na linha (ou num filho).
    focused: bool,
}

impl RowExpand {
    /// O ponteiro entrou na linha. `true` = iniciar o temporizador de intenção.
    pub fn pointer_enter(&mut self) -> bool {
        if self.hovered {
            return false;
        }
        self.hovered = true;
        self.hover_ready = false;
        true
    }

    /// O ponteiro já estava sobre a linha que estava expandida antes de as
    /// listas serem reconstruídas: continua expandida, sem novo atraso.
    pub fn pointer_restored(&mut self) {
        self.hovered = true;
        self.hover_ready = true;
    }

    /// O temporizador de intenção disparou.
    pub fn hover_elapsed(&mut self) {
        if self.hovered {
            self.hover_ready = true;
        }
    }

    /// O ponteiro saiu (ou deve ser esquecido: janela oculta, início de um
    /// arrastar). O chamador cancela o temporizador.
    pub fn pointer_leave(&mut self) {
        self.hovered = false;
        self.hover_ready = false;
    }

    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    /// Expandida pelo ponteiro (para manter o estado ao reconstruir as listas).
    pub fn hover_expanded(&self) -> bool {
        self.hovered && self.hover_ready
    }

    pub fn expanded(&self, ctx: ExpandCtx) -> bool {
        !ctx.dragging && (self.hover_expanded() || (self.focused && ctx.keyboard))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDLE: ExpandCtx = ExpandCtx {
        dragging: false,
        keyboard: false,
    };
    const KEYBOARD: ExpandCtx = ExpandCtx {
        dragging: false,
        keyboard: true,
    };
    const DRAGGING: ExpandCtx = ExpandCtx {
        dragging: true,
        keyboard: true,
    };

    #[test]
    fn starts_collapsed() {
        let s = RowExpand::default();
        assert!(!s.expanded(IDLE));
        assert!(!s.expanded(KEYBOARD));
    }

    #[test]
    fn hover_expands_only_after_delay() {
        let mut s = RowExpand::default();
        assert!(s.pointer_enter());
        assert!(!s.expanded(IDLE));
        s.hover_elapsed();
        assert!(s.expanded(IDLE));
        // Saída recolhe na hora.
        s.pointer_leave();
        assert!(!s.expanded(IDLE));
    }

    #[test]
    fn quick_sweep_never_expands() {
        let mut s = RowExpand::default();
        assert!(s.pointer_enter());
        s.pointer_leave();
        // Temporizador já cancelado; mesmo que dispare atrasado, nada muda.
        s.hover_elapsed();
        assert!(!s.expanded(IDLE));
    }

    #[test]
    fn reentering_restarts_delay() {
        let mut s = RowExpand::default();
        s.pointer_enter();
        s.hover_elapsed();
        s.pointer_leave();
        assert!(s.pointer_enter());
        assert!(!s.expanded(IDLE));
    }

    #[test]
    fn repeated_enter_does_not_restart_timer() {
        let mut s = RowExpand::default();
        assert!(s.pointer_enter());
        s.hover_elapsed();
        assert!(!s.pointer_enter());
        assert!(s.expanded(IDLE));
    }

    #[test]
    fn keyboard_focus_expands_and_collapses() {
        let mut s = RowExpand::default();
        s.set_focused(true);
        assert!(s.expanded(KEYBOARD));
        s.set_focused(false);
        assert!(!s.expanded(KEYBOARD));
    }

    #[test]
    fn focus_left_by_a_click_does_not_expand() {
        let mut s = RowExpand::default();
        s.set_focused(true);
        assert!(!s.expanded(IDLE));
    }

    #[test]
    fn focus_leaving_keeps_hover_expansion() {
        let mut s = RowExpand::default();
        s.set_focused(true);
        s.pointer_enter();
        s.hover_elapsed();
        s.set_focused(false);
        assert!(s.expanded(KEYBOARD));
        s.pointer_leave();
        assert!(!s.expanded(KEYBOARD));
    }

    #[test]
    fn pointer_leaving_keeps_focus_expansion() {
        let mut s = RowExpand::default();
        s.pointer_enter();
        s.hover_elapsed();
        s.set_focused(true);
        s.pointer_leave();
        assert!(s.expanded(KEYBOARD));
    }

    #[test]
    fn dragging_blocks_expansion() {
        let mut s = RowExpand::default();
        s.pointer_enter();
        s.hover_elapsed();
        s.set_focused(true);
        assert!(!s.expanded(DRAGGING));
        assert!(s.expanded(KEYBOARD));
    }

    #[test]
    fn restored_after_rebuild_expands_without_delay() {
        let mut s = RowExpand::default();
        s.pointer_restored();
        assert!(s.hover_expanded());
        assert!(s.expanded(IDLE));
        // Uma entrada real depois disso não reinicia o atraso.
        assert!(!s.pointer_enter());
        assert!(s.expanded(IDLE));
    }
}

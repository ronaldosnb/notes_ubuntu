//! Janela "modal" com o checklist (GTK4 + libadwaita).
//!
//! A janela é criada uma única vez e apenas mostrada/ocultada. Ela se oculta
//! com Esc, ao perder o foco (clique fora — mas não ao ser redimensionada ou
//! movida, ver [`crate::focus_guard`]) e pelo fechar do sistema. O botão "X"
//! do cabeçalho encerra o app inteiro.
//!
//! O estado (`TaskList`) é compartilhado com o `main.rs`; cada alteração passa
//! por [`Inner::apply`], que chama o callback de persistência (salvar) e
//! reconstrói as listas a partir do modelo. O tamanho da janela é guardado ao
//! ocultar e ao encerrar.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, glib, pango};

use crate::expand::{ExpandCtx, HOVER_DELAY, RowExpand};
use crate::focus_guard::FocusGuard;
use crate::model::{TaskId, TaskList};
use crate::storage::{self, MIN_WINDOW_SIZE, WindowSize};

/// Callback chamado depois de cada alteração no modelo. `Err(msg)` vira um toast.
pub type Persist = Box<dyn Fn(&TaskList) -> Result<(), String>>;

/// Tempo que a marcação fica visível antes de a atividade ir para "Concluídas".
const CHECK_DELAY: Duration = Duration::from_millis(250);
/// Um "alternar" que chega logo depois de a janela se ocultar por perder o foco
/// (ex.: o clique no ícone da barra tirou o foco) é ignorado: a janela já fechou.
const TOGGLE_GRACE: Duration = Duration::from_millis(400);
/// Depois de um arrastar, ignora a perda de foco por mais este tempo.
const DRAG_SETTLE: Duration = Duration::from_millis(300);

const CSS: &str = include_str!("style.css");
/// Domínio das mensagens de depuração (`G_MESSAGES_DEBUG=notes-ubuntu`).
const LOG_DOMAIN: &str = "notes-ubuntu";

/// Janela principal. Clonar é barato (mesma janela).
#[derive(Clone)]
pub struct NotesWindow {
    inner: Rc<Inner>,
}

impl NotesWindow {
    /// `size_path`: arquivo JSON com o tamanho da janela.
    pub fn new(
        app: &adw::Application,
        state: Rc<RefCell<TaskList>>,
        persist: Persist,
        size_path: PathBuf,
    ) -> Self {
        load_css();
        let inner = Rc::new(Inner::build(app, state, persist, size_path));
        inner.connect_signals();
        inner.rebuild(Focus::Keep);
        Self { inner }
    }

    /// Mostra se oculta; oculta se visível.
    pub fn toggle(&self) {
        let inner = &self.inner;
        if inner.window.is_visible() {
            inner.hide();
        } else if inner
            .auto_hidden_at
            .take()
            .is_some_and(|t| t.elapsed() < TOGGLE_GRACE)
        {
            // Acabou de fechar por perda de foco causada por este mesmo clique.
        } else {
            inner.show();
        }
    }

    pub fn show(&self) {
        self.inner.show();
    }

    /// Chamado ao encerrar o app: salva uma edição em linha aberta e o tamanho.
    pub fn shutdown(&self) {
        self.inner.finish_edit(true, Focus::Keep);
        self.inner.save_size();
    }
}

/// Para onde levar o foco do teclado depois de reconstruir as listas.
#[derive(Clone, Copy)]
enum Focus {
    /// Mantém o foco atual; se ele sumiu (widget destruído), vai para a entrada.
    Keep,
    /// Linha da atividade (pendente ou concluída).
    Row(TaskId),
}

struct RowParts {
    row: gtk::ListBoxRow,
    text_slot: gtk::Box,
    label: gtk::Label,
    /// Alça, caixa de marcar e botões: alinhados à primeira linha do texto.
    controls: Vec<gtk::Widget>,
    hover: Rc<RowHover>,
}

/// Texto recolhido (uma linha com "…") ou expandido (inteiro) de uma linha.
/// Os controladores da linha guardam só referências fracas a ele; ao ser
/// descartado (reconstrução das listas) cancela o temporizador pendente.
struct RowHover {
    label: gtk::Label,
    state: Cell<RowExpand>,
    timer: Cell<Option<glib::SourceId>>,
}

impl RowHover {
    fn update(&self, f: impl FnOnce(&mut RowExpand)) {
        let mut state = self.state.get();
        f(&mut state);
        self.state.set(state);
    }

    fn cancel_timer(&self) {
        if let Some(id) = self.timer.take() {
            id.remove();
        }
    }

    /// Esquece o ponteiro (cancela o atraso de intenção).
    fn forget_pointer(&self) {
        self.cancel_timer();
        self.update(RowExpand::pointer_leave);
    }

    fn apply(&self, ctx: ExpandCtx) {
        set_label_expanded(&self.label, self.state.get().expanded(ctx));
    }
}

impl Drop for RowHover {
    fn drop(&mut self) {
        self.cancel_timer();
    }
}

/// Recolhido: uma linha terminada em "…". Expandido: texto inteiro, quebrado.
fn set_label_expanded(label: &gtk::Label, expanded: bool) {
    label.set_wrap(expanded);
    label.set_ellipsize(if expanded {
        pango::EllipsizeMode::None
    } else {
        pango::EllipsizeMode::End
    });
}

/// Onde uma linha está: para saber se a mesma atividade continua no mesmo
/// lugar depois de reconstruir as listas.
#[derive(Clone, Copy, PartialEq, Eq)]
struct RowSlot {
    id: TaskId,
    done: bool,
    index: i32,
}

struct EditSession {
    id: TaskId,
    entry: gtk::Entry,
}

struct Inner {
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    subtitle: gtk::Label,
    quit_button: gtk::Button,
    add_entry: gtk::Entry,
    scrolled: gtk::ScrolledWindow,
    content: gtk::Box,
    empty_label: gtk::Label,
    pending_list: gtk::ListBox,
    done_section: gtk::Box,
    done_header: gtk::Button,
    done_title: gtk::Label,
    done_arrow: gtk::Image,
    done_clear: gtk::Button,
    done_revealer: gtk::Revealer,
    done_list: gtk::ListBox,

    state: Rc<RefCell<TaskList>>,
    persist: Persist,

    rows: RefCell<HashMap<TaskId, RowParts>>,
    edit: RefCell<Option<EditSession>>,
    /// Pendentes marcadas que ainda esperam o `CHECK_DELAY`.
    checking: RefCell<HashSet<TaskId>>,
    /// Toast com "Desfazer" atual (dispensado quando surge outro).
    undo_toast: RefCell<Option<adw::Toast>>,
    done_expanded: Cell<bool>,
    was_active: Cell<bool>,
    /// Id sendo arrastado (também indica "arrastar em andamento").
    drag_id: Cell<Option<TaskId>>,
    drag_settling: Cell<bool>,
    drag_hot: Cell<(f64, f64)>,
    /// Última entrada foi pelo teclado (ver `track_input_mode`).
    keyboard_mode: Cell<bool>,
    /// Posição do último movimento do ponteiro (ignora movimentos repetidos).
    last_motion: Cell<Option<(f64, f64)>>,
    auto_hidden_at: Cell<Option<Instant>>,
    /// Distingue "clique fora" de redimensionar/mover a própria janela.
    focus_guard: RefCell<FocusGuard>,
    size_path: PathBuf,
    /// Último tamanho gravado (evita regravar o mesmo valor a cada ocultar).
    saved_size: Cell<Option<WindowSize>>,
}

fn load_css() {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let provider = gtk::CssProvider::new();
    provider.load_from_string(CSS);
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

impl Inner {
    fn build(
        app: &adw::Application,
        state: Rc<RefCell<TaskList>>,
        persist: Persist,
        size_path: PathBuf,
    ) -> Self {
        // Cabeçalho compacto e arrastável, com o "X" que encerra o app.
        let title = gtk::Label::builder()
            .label("Atividades")
            .xalign(0.0)
            .css_classes(["title-3"])
            .build();
        let subtitle = gtk::Label::builder()
            .xalign(0.0)
            .css_classes(["caption", "dim-label"])
            .build();
        let titles = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .build();
        titles.append(&title);
        titles.append(&subtitle);
        let quit_button = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text("Encerrar o Notes Ubuntu")
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular", "notes-quit"])
            .build();
        quit_button.update_property(&[gtk::accessible::Property::Label(
            "Encerrar o Notes Ubuntu",
        )]);
        let header_box = gtk::Box::builder()
            .spacing(6)
            .css_classes(["notes-header"])
            .build();
        header_box.append(&titles);
        header_box.append(&quit_button);
        let header = gtk::WindowHandle::builder().child(&header_box).build();

        let add_entry = gtk::Entry::builder()
            .placeholder_text("Adicionar atividade…")
            .primary_icon_name("list-add-symbolic")
            .input_hints(gtk::InputHints::NO_EMOJI)
            .margin_start(12)
            .margin_end(12)
            .margin_top(6)
            .margin_bottom(6)
            .build();
        add_entry.update_property(&[gtk::accessible::Property::Label("Adicionar atividade")]);

        // Pendentes.
        let empty_label = gtk::Label::builder()
            .label("Nenhuma atividade pendente")
            .halign(gtk::Align::Center)
            .css_classes(["dim-label", "empty-state"])
            .build();
        let pending_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();

        // Concluídas.
        let done_title = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["heading"])
            .build();
        let done_arrow = gtk::Image::from_icon_name("pan-down-symbolic");
        let header_inner = gtk::Box::builder().spacing(6).build();
        header_inner.append(&done_arrow);
        header_inner.append(&done_title);
        let done_header = gtk::Button::builder()
            .child(&header_inner)
            .hexpand(true)
            .css_classes(["flat"])
            .tooltip_text("Mostrar/ocultar concluídas")
            .build();
        let done_clear = gtk::Button::builder()
            .label("Limpar")
            .valign(gtk::Align::Center)
            .css_classes(["flat", "destructive-action"])
            .tooltip_text("Remover todas as concluídas")
            .build();
        let done_header_row = gtk::Box::builder()
            .spacing(6)
            .css_classes(["done-header"])
            .build();
        done_header_row.append(&done_header);
        done_header_row.append(&done_clear);
        let done_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        let done_revealer = gtk::Revealer::builder()
            .child(&done_list)
            .reveal_child(true)
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .build();
        let done_section = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .build();
        done_section.append(&done_header_row);
        done_section.append(&done_revealer);

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .margin_start(12)
            .margin_end(12)
            .margin_top(6)
            .margin_bottom(18)
            .build();
        content.append(&empty_label);
        content.append(&pending_list);
        content.append(&done_section);

        let viewport = gtk::Viewport::builder()
            .scroll_to_focus(true)
            .child(&content)
            .build();
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&viewport)
            .build();

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .build();
        root.append(&header);
        root.append(&add_entry);
        root.append(&scrolled);
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&root));

        let size = storage::load_window_size(&size_path);
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Atividades")
            .resizable(true)
            .default_width(size.width)
            .default_height(size.height)
            .width_request(MIN_WINDOW_SIZE.width)
            .height_request(MIN_WINDOW_SIZE.height)
            .content(&toasts)
            .build();

        Self {
            window,
            toasts,
            subtitle,
            quit_button,
            add_entry,
            scrolled,
            content,
            empty_label,
            pending_list,
            done_section,
            done_header,
            done_title,
            done_arrow,
            done_clear,
            done_revealer,
            done_list,
            state,
            persist,
            rows: RefCell::default(),
            edit: RefCell::default(),
            checking: RefCell::default(),
            undo_toast: RefCell::default(),
            done_expanded: Cell::new(true),
            was_active: Cell::new(false),
            drag_id: Cell::new(None),
            drag_settling: Cell::new(false),
            drag_hot: Cell::new((0.0, 0.0)),
            keyboard_mode: Cell::new(false),
            last_motion: Cell::new(None),
            auto_hidden_at: Cell::new(None),
            focus_guard: RefCell::default(),
            size_path,
            saved_size: Cell::new(Some(size)),
        }
    }

    fn connect_signals(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);

        self.window.connect_close_request(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(inner) = weak.upgrade() {
                    inner.hide();
                }
                glib::Propagation::Stop
            }
        ));

        // Esc fecha (fase bubble: a edição em linha intercepta antes).
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[strong]
            weak,
            move |_, key, _, state| {
                if key == gdk::Key::Escape && !has_modifiers(state) {
                    if let Some(inner) = weak.upgrade() {
                        inner.hide();
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        ));
        self.window.add_controller(keys);

        // Botões/toques sobre a nossa superfície (fase capture na própria
        // janela: vê também a borda de redimensionar, que não tem widget filho,
        // e o cabeçalho arrastável). Só observa; nunca consome o evento.
        let pointer = gtk::EventControllerLegacy::new();
        pointer.set_propagation_phase(gtk::PropagationPhase::Capture);
        pointer.connect_event(glib::clone!(
            #[strong]
            weak,
            move |_, event| {
                if let Some(inner) = weak.upgrade() {
                    inner.track_pointer(event);
                    inner.track_input_mode(event);
                }
                glib::Propagation::Proceed
            }
        ));
        self.window.add_controller(pointer);

        // Ponteiro saiu da janela: é uso do mouse, e nenhuma linha continua
        // "sob o mouse" (rede de segurança para linhas recriadas sob o
        // ponteiro parado).
        let motion = gtk::EventControllerMotion::new();
        motion.connect_leave(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(inner) = weak.upgrade() {
                    inner.keyboard_mode.set(false);
                    inner.forget_pointer();
                }
            }
        ));
        self.window.add_controller(motion);

        // Mudanças de tamanho da superfície (redimensionar interativo).
        self.window.connect_realize(glib::clone!(
            #[strong]
            weak,
            move |window| {
                let Some(surface) = window.surface() else { return };
                let on_resize = glib::clone!(
                    #[strong]
                    weak,
                    move |surface: &gdk::Surface| {
                        if let Some(inner) = weak.upgrade() {
                            glib::g_debug!(
                                LOG_DOMAIN,
                                "surface {}x{}",
                                surface.width(),
                                surface.height()
                            );
                            inner.focus_guard.borrow_mut().resized(Instant::now());
                        }
                    }
                );
                surface.connect_width_notify(on_resize.clone());
                surface.connect_height_notify(on_resize);
            }
        ));

        // Clique fora: a janela deixou de ser ativa enquanto visível.
        self.window.connect_is_active_notify(glib::clone!(
            #[strong]
            weak,
            move |window| {
                let Some(inner) = weak.upgrade() else { return };
                let active = window.is_active();
                let was_active = inner.was_active.replace(active);
                glib::g_debug!(LOG_DOMAIN, "is-active {was_active} -> {active}");
                if active {
                    inner.focus_guard.borrow_mut().focus_gained();
                    return;
                }
                let dragging = inner.drag_id.get().is_some() || inner.drag_settling.get();
                if !was_active || !window.is_visible() || dragging {
                    return;
                }
                if !inner.focus_guard.borrow_mut().focus_lost(Instant::now()) {
                    // Nosso próprio redimensionar/mover: continua aberta.
                    glib::g_debug!(LOG_DOMAIN, "perda de foco ignorada (grab da janela)");
                    return;
                }
                inner.auto_hidden_at.set(Some(Instant::now()));
                inner.hide();
            }
        ));

        // "X": encerra o app (a barra superior o inicia de novo).
        self.quit_button.connect_clicked(glib::clone!(
            #[strong]
            weak,
            move |_| {
                let Some(inner) = weak.upgrade() else { return };
                // Ocultar salva a edição em linha aberta e o tamanho.
                inner.hide();
                if let Some(app) = inner.window.application() {
                    app.quit();
                }
            }
        ));

        self.add_entry.connect_activate(glib::clone!(
            #[strong]
            weak,
            move |entry| {
                let Some(inner) = weak.upgrade() else { return };
                let text = entry.text();
                if let Some(id) = inner.apply(Focus::Keep, |list| list.add(&text)) {
                    entry.set_text("");
                    inner.scroll_to_row(id);
                }
            }
        ));

        self.done_header.connect_clicked(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(inner) = weak.upgrade() {
                    let expanded = !inner.done_expanded.get();
                    inner.done_expanded.set(expanded);
                    inner.update_done_expander();
                }
            }
        ));

        self.done_clear.connect_clicked(glib::clone!(
            #[strong]
            weak,
            move |_| {
                let Some(inner) = weak.upgrade() else { return };
                let cleared = inner.apply(Focus::Keep, |list| list.clear_done());
                if cleared.is_empty() {
                    return;
                }
                let title = removed_summary(cleared.len());
                let cleared = RefCell::new(Some(cleared));
                inner.undo_toast(&title, move |inner| {
                    if let Some(tasks) = cleared.take() {
                        inner.apply(Focus::Keep, |list| list.restore_done(tasks));
                    }
                });
            }
        ));
    }

    // ----- mostrar / ocultar -------------------------------------------------

    fn show(&self) {
        self.auto_hidden_at.set(None);
        self.focus_guard.borrow_mut().reset();
        self.window.present();
        self.add_entry.grab_focus();
    }

    fn hide(self: &Rc<Self>) {
        self.finish_edit(true, Focus::Keep);
        self.clear_drop_indicators();
        self.forget_pointer();
        self.was_active.set(false);
        self.focus_guard.borrow_mut().reset();
        self.save_size();
        self.window.set_visible(false);
    }

    /// Grava o tamanho padrão atual da janela (o GTK o atualiza quando o
    /// usuário redimensiona), se mudou. Erros só vão para o stderr.
    fn save_size(&self) {
        let (width, height) = self.window.default_size();
        if width <= 0 || height <= 0 {
            return;
        }
        let size = WindowSize { width, height }.clamped();
        if self.saved_size.get() == Some(size) {
            return;
        }
        match storage::save_window_size(&self.size_path, size) {
            Ok(()) => self.saved_size.set(Some(size)),
            Err(e) => eprintln!(
                "notes-ubuntu: não foi possível salvar o tamanho da janela em {}: {e}",
                self.size_path.display()
            ),
        }
    }

    /// Teclado ou mouse: o foco do teclado só expande uma linha enquanto o
    /// usuário está navegando pelo teclado (não quando o foco ficou na linha
    /// por causa de um clique). Uma tecla liga; um clique ou um movimento real
    /// do ponteiro desliga.
    fn track_input_mode(&self, event: &gdk::Event) {
        let keyboard = match event.event_type() {
            // Só modificadores (ex.: Alt de um Alt+Tab) não contam.
            gdk::EventType::KeyPress => {
                if event
                    .downcast_ref::<gdk::KeyEvent>()
                    .is_some_and(|key| key.is_modifier())
                {
                    return;
                }
                true
            }
            gdk::EventType::ButtonPress | gdk::EventType::TouchBegin => false,
            gdk::EventType::MotionNotify => {
                let pos = event.position();
                if self.last_motion.replace(pos) == pos {
                    return;
                }
                false
            }
            _ => return,
        };
        if self.keyboard_mode.replace(keyboard) != keyboard {
            self.refresh_expansion();
        }
    }

    /// Alimenta o [`FocusGuard`] com os eventos de botão/toque da janela.
    fn track_pointer(&self, event: &gdk::Event) {
        let now = Instant::now();
        let mut guard = self.focus_guard.borrow_mut();
        match event.event_type() {
            gdk::EventType::ButtonPress | gdk::EventType::TouchBegin => {
                glib::g_debug!(LOG_DOMAIN, "press {:?}", event.position());
                guard.pointer_pressed(now);
            }
            gdk::EventType::ButtonRelease
            | gdk::EventType::TouchEnd
            | gdk::EventType::TouchCancel => {
                glib::g_debug!(LOG_DOMAIN, "release");
                guard.pointer_released(now);
            }
            gdk::EventType::MotionNotify | gdk::EventType::EnterNotify
                if !event.modifier_state().intersects(
                    gdk::ModifierType::BUTTON1_MASK
                        | gdk::ModifierType::BUTTON2_MASK
                        | gdk::ModifierType::BUTTON3_MASK
                        | gdk::ModifierType::BUTTON4_MASK
                        | gdk::ModifierType::BUTTON5_MASK,
                ) =>
            {
                guard.pointer_idle();
            }
            _ => {}
        }
    }

    // ----- modelo ------------------------------------------------------------

    /// Aplica uma alteração ao modelo (salvando antes uma edição em linha em
    /// andamento), persiste se algo mudou e reconstrói as listas.
    fn apply<R>(self: &Rc<Self>, focus: Focus, f: impl FnOnce(&mut TaskList) -> R) -> R {
        let open_edit = self.edit.borrow_mut().take();
        let (result, changed) = {
            let mut list = self.state.borrow_mut();
            let before = list.clone();
            if let Some(session) = open_edit {
                list.edit(session.id, &session.entry.text());
            }
            let result = f(&mut list);
            let changed = *list != before;
            (result, changed)
        };
        if changed {
            self.save();
        }
        self.rebuild(focus);
        result
    }

    fn save(&self) {
        let result = (self.persist)(&self.state.borrow());
        if let Err(e) = result {
            eprintln!("notes-ubuntu: não foi possível salvar: {e}");
            let toast = adw::Toast::builder()
                .title(format!("Não foi possível salvar: {e}"))
                .use_markup(false)
                .timeout(6)
                .build();
            self.toasts.add_toast(toast);
        }
    }

    fn undo_toast(self: &Rc<Self>, title: &str, undo: impl Fn(&Rc<Self>) + 'static) {
        if let Some(old) = self.undo_toast.take() {
            old.dismiss();
        }
        let toast = adw::Toast::builder()
            .title(title)
            .use_markup(false)
            .button_label("Desfazer")
            .build();
        let weak = Rc::downgrade(self);
        toast.connect_button_clicked(move |_| {
            if let Some(inner) = weak.upgrade() {
                undo(&inner);
            }
        });
        self.toasts.add_toast(toast.clone());
        self.undo_toast.replace(Some(toast));
    }

    // ----- construção das listas ---------------------------------------------

    fn rebuild(self: &Rc<Self>, focus: Focus) {
        // Uma edição ainda aberta aqui é descartada (quem altera o modelo usa
        // `apply`, que já a salvou).
        self.edit.borrow_mut().take();
        let (pending, done) = {
            let list = self.state.borrow();
            (list.pending().to_vec(), list.done().to_vec())
        };
        self.checking
            .borrow_mut()
            .retain(|id| pending.iter().any(|t| t.id == *id));

        // Linha expandida pelo ponteiro: se a mesma atividade continuar no
        // mesmo lugar (ex.: fim de uma edição em linha), segue expandida.
        let hovered = self.hovered_slot();

        self.rows.borrow_mut().clear();
        self.pending_list.remove_all();
        self.done_list.remove_all();

        for task in &pending {
            let checked = self.checking.borrow().contains(&task.id);
            let parts = self.build_row(task.id, &task.text, false, checked);
            self.pending_list.append(&parts.row);
            self.rows.borrow_mut().insert(task.id, parts);
        }
        for task in &done {
            let parts = self.build_row(task.id, &task.text, true, true);
            self.done_list.append(&parts.row);
            self.rows.borrow_mut().insert(task.id, parts);
        }
        for parts in self.rows.borrow().values() {
            align_to_first_line(parts);
        }
        if let Some(slot) = hovered
            && self.slot_of(slot.id) == Some(slot)
        {
            self.restore_hover(slot.id);
        }

        self.subtitle.set_label(&pending_summary(pending.len()));
        self.pending_list.set_visible(!pending.is_empty());
        self.empty_label.set_visible(pending.is_empty());
        self.done_section.set_visible(!done.is_empty());
        self.done_title
            .set_label(&format!("Concluídas ({})", done.len()));
        self.update_done_expander();
        self.restore_focus(focus);
    }

    fn update_done_expander(&self) {
        let expanded = self.done_expanded.get();
        self.done_revealer.set_reveal_child(expanded);
        self.done_arrow.set_icon_name(Some(if expanded {
            "pan-down-symbolic"
        } else {
            "pan-end-symbolic"
        }));
    }

    fn restore_focus(&self, focus: Focus) {
        if !self.window.is_visible() {
            return;
        }
        if let Focus::Row(id) = focus
            && let Some(parts) = self.rows.borrow().get(&id)
            && parts.row.is_mapped()
            && parts.row.grab_focus()
        {
            return;
        }
        let lost = match gtk::prelude::GtkWindowExt::focus(&self.window) {
            None => true,
            Some(w) => w.root().is_none() || !w.is_mapped(),
        };
        if lost {
            self.add_entry.grab_focus();
        }
    }

    fn build_row(self: &Rc<Self>, id: TaskId, text: &str, done: bool, checked: bool) -> RowParts {
        let weak = Rc::downgrade(self);
        let row = gtk::ListBoxRow::builder()
            .activatable(false)
            .selectable(false)
            .css_classes(["task-row"])
            .build();
        // Tudo alinhado ao topo (ver `align_to_first_line`): ao expandir o
        // texto, os controles ficam na altura da primeira linha.
        let hbox = gtk::Box::builder()
            .spacing(6)
            .margin_start(6)
            .margin_end(6)
            .margin_top(4)
            .margin_bottom(4)
            .valign(gtk::Align::Center)
            .build();
        let mut controls: Vec<gtk::Widget> = Vec::with_capacity(4);

        if !done {
            let handle = gtk::Image::builder()
                .icon_name("list-drag-handle-symbolic")
                .valign(gtk::Align::Start)
                .tooltip_text("Arraste para reordenar (ou Alt+↑/↓)")
                .css_classes(["drag-handle"])
                .build();
            hbox.append(&handle);
            controls.push(handle.upcast());
        }

        let check = gtk::CheckButton::builder()
            .active(checked)
            .valign(gtk::Align::Start)
            .tooltip_text(if done {
                "Marcar como pendente"
            } else {
                "Concluir"
            })
            .build();
        check.update_property(&[gtk::accessible::Property::Label(text)]);
        hbox.append(&check);
        controls.push(check.clone().upcast());

        let label = gtk::Label::builder()
            .label(text)
            .wrap_mode(pango::WrapMode::WordChar)
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["task-text"])
            .build();
        if done {
            label.add_css_class("done");
            label.add_css_class("dim-label");
        }
        set_label_expanded(&label, false);
        let double_click = gtk::GestureClick::new();
        double_click.connect_pressed(glib::clone!(
            #[strong]
            weak,
            move |gesture, n_press, _, _| {
                if n_press == 2 {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    if let Some(inner) = weak.upgrade() {
                        inner.start_edit(id);
                    }
                }
            }
        ));
        label.add_controller(double_click);
        let text_slot = gtk::Box::builder()
            .hexpand(true)
            .valign(gtk::Align::Start)
            .build();
        text_slot.append(&label);
        hbox.append(&text_slot);

        let edit_button = icon_button("document-edit-symbolic", "Editar");
        edit_button.connect_clicked(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(inner) = weak.upgrade() {
                    inner.start_edit(id);
                }
            }
        ));
        hbox.append(&edit_button);
        controls.push(edit_button.upcast());

        let delete_button = icon_button("user-trash-symbolic", "Excluir");
        delete_button.connect_clicked(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(inner) = weak.upgrade() {
                    inner.delete(id);
                }
            }
        ));
        hbox.append(&delete_button);
        controls.push(delete_button.upcast());

        row.set_child(Some(&hbox));

        let hover = Rc::new(RowHover {
            label: label.clone(),
            state: Cell::default(),
            timer: Cell::default(),
        });
        self.setup_expand(&row, &hover);

        if done {
            check.connect_toggled(glib::clone!(
                #[strong]
                weak,
                move |check| {
                    if !check.is_active()
                        && let Some(inner) = weak.upgrade()
                    {
                        inner.apply(Focus::Keep, |list| list.set_done(id, false));
                    }
                }
            ));
        } else {
            check.connect_toggled(glib::clone!(
                #[strong]
                weak,
                move |check| {
                    let Some(inner) = weak.upgrade() else { return };
                    if check.is_active() {
                        inner.checking.borrow_mut().insert(id);
                        let weak = weak.clone();
                        glib::timeout_add_local_once(CHECK_DELAY, move || {
                            if let Some(inner) = weak.upgrade() {
                                inner.complete_checked(id);
                            }
                        });
                    } else {
                        inner.checking.borrow_mut().remove(&id);
                    }
                }
            ));
            self.setup_reorder(&row, id, text);
        }

        RowParts {
            row,
            text_slot,
            label,
            controls,
            hover,
        }
    }

    // ----- texto recolhido / expandido ---------------------------------------

    fn expand_ctx(&self) -> ExpandCtx {
        ExpandCtx {
            dragging: self.drag_id.get().is_some(),
            keyboard: self.keyboard_mode.get(),
        }
    }

    /// Reaplica o estado de todas as linhas (arrastar começou/terminou,
    /// alternou entre teclado e mouse).
    fn refresh_expansion(&self) {
        let ctx = self.expand_ctx();
        for parts in self.rows.borrow().values() {
            parts.hover.apply(ctx);
        }
    }

    /// Esquece o ponteiro em todas as linhas e as recolhe (a menos que o foco
    /// do teclado esteja nelas).
    fn forget_pointer(&self) {
        let ctx = self.expand_ctx();
        for parts in self.rows.borrow().values() {
            parts.hover.forget_pointer();
            parts.hover.apply(ctx);
        }
    }

    /// Ponteiro (com atraso de intenção) e foco do teclado expandem a linha.
    fn setup_expand(self: &Rc<Self>, row: &gtk::ListBoxRow, hover: &Rc<RowHover>) {
        let weak = Rc::downgrade(self);
        let weak_hover = Rc::downgrade(hover);

        let motion = gtk::EventControllerMotion::new();
        motion.connect_enter(glib::clone!(
            #[strong]
            weak,
            #[strong]
            weak_hover,
            move |_, _, _| {
                let (Some(inner), Some(hover)) = (weak.upgrade(), weak_hover.upgrade()) else {
                    return;
                };
                let mut start = false;
                hover.update(|s| start = s.pointer_enter());
                if start {
                    hover.cancel_timer();
                    let weak = weak.clone();
                    let weak_hover = weak_hover.clone();
                    let id = glib::timeout_add_local_once(HOVER_DELAY, move || {
                        let (Some(inner), Some(hover)) = (weak.upgrade(), weak_hover.upgrade())
                        else {
                            return;
                        };
                        // Já disparou: não pode mais ser removido.
                        hover.timer.take();
                        hover.update(RowExpand::hover_elapsed);
                        hover.apply(inner.expand_ctx());
                    });
                    hover.timer.set(Some(id));
                }
                hover.apply(inner.expand_ctx());
            }
        ));
        motion.connect_leave(glib::clone!(
            #[strong]
            weak,
            #[strong]
            weak_hover,
            move |_| {
                let (Some(inner), Some(hover)) = (weak.upgrade(), weak_hover.upgrade()) else {
                    return;
                };
                hover.forget_pointer();
                hover.apply(inner.expand_ctx());
            }
        ));
        row.add_controller(motion);

        let focus = gtk::EventControllerFocus::new();
        focus.connect_contains_focus_notify(glib::clone!(
            #[strong]
            weak,
            #[strong]
            weak_hover,
            move |focus| {
                let (Some(inner), Some(hover)) = (weak.upgrade(), weak_hover.upgrade()) else {
                    return;
                };
                let focused = focus.contains_focus();
                hover.update(|s| s.set_focused(focused));
                hover.apply(inner.expand_ctx());
            }
        ));
        row.add_controller(focus);
    }

    /// Posição (lista, índice) de uma linha.
    fn slot_of(&self, id: TaskId) -> Option<RowSlot> {
        let rows = self.rows.borrow();
        let row = &rows.get(&id)?.row;
        Some(RowSlot {
            id,
            done: row.parent().as_ref() == Some(self.done_list.upcast_ref()),
            index: row.index(),
        })
    }

    /// Linha atualmente expandida pelo ponteiro.
    fn hovered_slot(&self) -> Option<RowSlot> {
        let id = self
            .rows
            .borrow()
            .iter()
            .find(|(_, p)| p.hover.state.get().hover_expanded())
            .map(|(id, _)| *id)?;
        self.slot_of(id)
    }

    /// Marca a linha recém-criada como sob o ponteiro (já expandida) e, depois
    /// do próximo layout, confere se o ponteiro está mesmo sobre ela.
    fn restore_hover(self: &Rc<Self>, id: TaskId) {
        let Some(hover) = self.rows.borrow().get(&id).map(|p| p.hover.clone()) else {
            return;
        };
        glib::g_debug!(LOG_DOMAIN, "linha {id}: continua expandida após reconstruir");
        hover.update(RowExpand::pointer_restored);
        hover.apply(self.expand_ctx());

        let weak = Rc::downgrade(self);
        let weak_hover = Rc::downgrade(&hover);
        let frames = Cell::new(0);
        // Callbacks de tick rodam antes do layout do mesmo quadro: espera o
        // segundo, quando as linhas novas já têm posição.
        self.window.add_tick_callback(move |_, _| {
            frames.set(frames.get() + 1);
            if frames.get() < 2 {
                return glib::ControlFlow::Continue;
            }
            if let (Some(inner), Some(hover)) = (weak.upgrade(), weak_hover.upgrade())
                && hover.state.get().hover_expanded()
                && inner.row_under_pointer() != Some(id)
            {
                glib::g_debug!(LOG_DOMAIN, "linha {id}: ponteiro não está mais nela");
                hover.forget_pointer();
                hover.apply(inner.expand_ctx());
            }
            glib::ControlFlow::Break
        });
    }

    /// Atividade cuja linha está sob o ponteiro, se houver.
    fn row_under_pointer(&self) -> Option<TaskId> {
        let surface = self.window.surface()?;
        let pointer = surface.display().default_seat()?.pointer()?;
        let (x, y, _) = surface.device_position(&pointer)?;
        let (dx, dy) = self.window.surface_transform();
        let picked = self.window.pick(x - dx, y - dy, gtk::PickFlags::DEFAULT)?;
        let row = picked.ancestor(gtk::ListBoxRow::static_type())?;
        self.rows
            .borrow()
            .iter()
            .find(|(_, p)| p.row.upcast_ref::<gtk::Widget>() == &row)
            .map(|(id, _)| *id)
    }

    // ----- ações -------------------------------------------------------------

    fn complete_checked(self: &Rc<Self>, id: TaskId) {
        // Desmarcada nesse meio tempo, ou já não está nas pendentes: nada a fazer.
        if !self.checking.borrow_mut().remove(&id) {
            return;
        }
        let still_pending = self.state.borrow().pending().iter().any(|t| t.id == id);
        if still_pending {
            self.apply(Focus::Keep, |list| list.set_done(id, true));
        }
    }

    fn delete(self: &Rc<Self>, id: TaskId) {
        let Some(removed) = self.apply(Focus::Keep, |list| list.remove(id)) else {
            return;
        };
        let removed = RefCell::new(Some(removed));
        self.undo_toast("Atividade excluída", move |inner| {
            if let Some(removed) = removed.take() {
                let id = removed.task.id;
                inner.apply(Focus::Row(id), |list| list.restore(removed));
            }
        });
    }

    fn move_by(self: &Rc<Self>, id: TaskId, delta: isize) {
        let (from, len) = {
            let list = self.state.borrow();
            let pending = list.pending();
            let Some(from) = pending.iter().position(|t| t.id == id) else {
                return;
            };
            (from, pending.len())
        };
        let to = from.saturating_add_signed(delta).min(len.saturating_sub(1));
        if to != from {
            self.apply(Focus::Row(id), |list| list.move_pending(id, to));
            self.scroll_to_row(id);
        }
    }

    // ----- edição em linha ---------------------------------------------------

    fn start_edit(self: &Rc<Self>, id: TaskId) {
        let current = self.edit.borrow().as_ref().map(|s| s.id);
        match current {
            Some(cur) if cur == id => return,
            Some(_) => self.finish_edit(true, Focus::Keep),
            None => {}
        }
        let Some(text) = self.state.borrow().get(id).map(|t| t.text.clone()) else {
            return;
        };
        let rows = self.rows.borrow();
        let Some(parts) = rows.get(&id) else { return };

        let entry = gtk::Entry::builder()
            .text(text.as_str())
            .hexpand(true)
            .input_hints(gtk::InputHints::NO_EMOJI)
            .build();
        entry.update_property(&[gtk::accessible::Property::Label("Editar atividade")]);
        let weak = Rc::downgrade(self);

        entry.connect_activate(glib::clone!(
            #[strong]
            weak,
            move |entry| {
                if let Some(inner) = weak.upgrade() {
                    inner.finish_edit_of(entry, true, Focus::Row(id));
                }
            }
        ));

        // Esc só cancela a edição (fase capture: antes do Esc da janela).
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[strong]
            weak,
            #[weak]
            entry,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, state| {
                if key == gdk::Key::Escape && !has_modifiers(state) {
                    if let Some(inner) = weak.upgrade() {
                        inner.finish_edit_of(&entry, false, Focus::Row(id));
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        ));
        entry.add_controller(keys);

        // Perder o foco salva (adiado: o foco pode sair porque a linha está
        // sendo destruída no meio de uma reconstrução).
        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave(glib::clone!(
            #[strong]
            weak,
            #[weak]
            entry,
            move |_| {
                let weak = weak.clone();
                glib::idle_add_local_once(move || {
                    if let Some(inner) = weak.upgrade() {
                        inner.finish_edit_of(&entry, true, Focus::Keep);
                    }
                });
            }
        ));
        entry.add_controller(focus);

        parts.text_slot.remove(&parts.label);
        parts.text_slot.append(&entry);
        // A entrada tem a altura dos botões: centralizada, sem o recuo do texto.
        parts.text_slot.set_margin_top(0);
        parts.text_slot.set_valign(gtk::Align::Center);
        drop(rows);
        self.edit.replace(Some(EditSession {
            id,
            entry: entry.clone(),
        }));
        entry.grab_focus();
        entry.select_region(0, -1);
    }

    /// Termina a edição somente se `entry` ainda for a da sessão atual.
    fn finish_edit_of(self: &Rc<Self>, entry: &gtk::Entry, save: bool, focus: Focus) {
        let is_current = self
            .edit
            .borrow()
            .as_ref()
            .is_some_and(|s| &s.entry == entry);
        if is_current {
            self.finish_edit(save, focus);
        }
    }

    /// Salva (se `save` e o texto não for vazio) ou cancela a edição aberta.
    fn finish_edit(self: &Rc<Self>, save: bool, focus: Focus) {
        let Some(session) = self.edit.borrow_mut().take() else {
            return;
        };
        let text = session.entry.text();
        if save && !text.trim().is_empty() {
            self.apply(focus, |list| list.edit(session.id, &text));
        } else {
            self.rebuild(focus);
        }
    }

    // ----- reordenar ---------------------------------------------------------

    fn setup_reorder(self: &Rc<Self>, row: &gtk::ListBoxRow, id: TaskId, text: &str) {
        let text = text.to_owned();
        let weak = Rc::downgrade(self);

        let source = gtk::DragSource::builder()
            .actions(gdk::DragAction::MOVE)
            .build();
        source.connect_prepare(glib::clone!(
            #[strong]
            weak,
            move |_, x, y| {
                let inner = weak.upgrade()?;
                // Arrastar dentro da entrada de edição seleciona texto.
                if inner.edit.borrow().as_ref().is_some_and(|s| s.id == id) {
                    return None;
                }
                inner.drag_hot.set((x, y));
                Some(gdk::ContentProvider::for_value(&id.to_value()))
            }
        ));
        source.connect_drag_begin(glib::clone!(
            #[strong]
            weak,
            #[weak]
            row,
            move |_, drag| {
                let Some(inner) = weak.upgrade() else { return };
                inner.drag_id.set(Some(id));
                // Nada expandido durante o arrastar.
                inner.refresh_expansion();
                // Prévia com fundo próprio (a linha é transparente na boxed-list).
                let preview = drag_preview(&text, row.width());
                gtk::DragIcon::for_drag(drag).set_child(Some(&preview));
                let (x, y) = inner.drag_hot.get();
                drag.set_hotspot(x as i32, y as i32);
                row.add_css_class("dragging");
            }
        ));
        source.connect_drag_end(glib::clone!(
            #[strong]
            weak,
            #[weak]
            row,
            move |_, _, _| {
                row.remove_css_class("dragging");
                let Some(inner) = weak.upgrade() else { return };
                inner.drag_id.set(None);
                inner.clear_drop_indicators();
                inner.refresh_expansion();
                // O foco pode voltar à janela só um pouco depois do fim do arrastar.
                inner.drag_settling.set(true);
                let weak = weak.clone();
                glib::timeout_add_local_once(DRAG_SETTLE, move || {
                    if let Some(inner) = weak.upgrade() {
                        inner.drag_settling.set(false);
                        inner.was_active.set(inner.window.is_active());
                    }
                });
            }
        ));
        row.add_controller(source);

        let target = gtk::DropTarget::new(u64::static_type(), gdk::DragAction::MOVE);
        let hover = glib::clone!(
            #[strong]
            weak,
            #[weak]
            row,
            #[upgrade_or]
            gdk::DragAction::empty(),
            move |_: &gtk::DropTarget, _: f64, y: f64| {
                let Some(inner) = weak.upgrade() else {
                    return gdk::DragAction::empty();
                };
                inner.show_drop_indicator(&row, id, y >= f64::from(row.height()) / 2.0);
                gdk::DragAction::MOVE
            }
        );
        let hover = Rc::new(hover);
        target.connect_enter(glib::clone!(
            #[strong]
            hover,
            move |t, _, y| hover(t, 0.0, y)
        ));
        target.connect_motion(move |t, _, y| hover(t, 0.0, y));
        target.connect_leave(glib::clone!(
            #[weak]
            row,
            move |_| {
                row.remove_css_class("drop-above");
                row.remove_css_class("drop-below");
            }
        ));
        target.connect_drop(glib::clone!(
            #[strong]
            weak,
            #[weak]
            row,
            #[upgrade_or]
            false,
            move |_, value, _, y| {
                let Some(inner) = weak.upgrade() else {
                    return false;
                };
                inner.clear_drop_indicators();
                let Ok(source_id) = value.get::<u64>() else {
                    return false;
                };
                let after = y >= f64::from(row.height()) / 2.0;
                // Reconstrói fora do sinal do alvo (que será destruído).
                let weak = weak.clone();
                glib::idle_add_local_once(move || {
                    if let Some(inner) = weak.upgrade() {
                        inner.drop_task(source_id, id, after);
                    }
                });
                true
            }
        ));
        row.add_controller(target);

        // Alt+↑ / Alt+↓ na linha focada.
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[strong]
            weak,
            move |_, key, _, state| {
                let mods = state & modifier_mask();
                if mods != gdk::ModifierType::ALT_MASK {
                    return glib::Propagation::Proceed;
                }
                let delta = match key {
                    gdk::Key::Up | gdk::Key::KP_Up => -1,
                    gdk::Key::Down | gdk::Key::KP_Down => 1,
                    _ => return glib::Propagation::Proceed,
                };
                let Some(inner) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                if inner.edit.borrow().is_some() {
                    return glib::Propagation::Proceed;
                }
                inner.move_by(id, delta);
                glib::Propagation::Stop
            }
        ));
        row.add_controller(keys);
    }

    fn pending_index(&self, id: TaskId) -> Option<usize> {
        self.state.borrow().pending().iter().position(|t| t.id == id)
    }

    fn show_drop_indicator(&self, row: &gtk::ListBoxRow, target_id: TaskId, after: bool) {
        let useful = match (
            self.drag_id.get().and_then(|s| self.pending_index(s)),
            self.pending_index(target_id),
        ) {
            (Some(from), Some(target)) => drop_index(from, target, after) != from,
            // Arrasto vindo de fora (não deveria acontecer): mostra mesmo assim.
            _ => true,
        };
        self.clear_drop_indicators();
        if useful {
            row.add_css_class(if after { "drop-below" } else { "drop-above" });
        }
    }

    fn clear_drop_indicators(&self) {
        for parts in self.rows.borrow().values() {
            parts.row.remove_css_class("drop-above");
            parts.row.remove_css_class("drop-below");
        }
    }

    fn drop_task(self: &Rc<Self>, source_id: TaskId, target_id: TaskId, after: bool) {
        let (Some(from), Some(target)) = (self.pending_index(source_id), self.pending_index(target_id))
        else {
            return;
        };
        let to = drop_index(from, target, after);
        if to != from {
            self.apply(Focus::Keep, |list| list.move_pending(source_id, to));
        }
    }

    /// Rola a lista até a linha (após o próximo layout).
    fn scroll_to_row(&self, id: TaskId) {
        let Some(row) = self.rows.borrow().get(&id).map(|p| p.row.clone()) else {
            return;
        };
        let scrolled = self.scrolled.clone();
        let content = self.content.clone();
        row.add_tick_callback(move |row, _| {
            if let Some(bounds) = row.compute_bounds(&content) {
                let adj = scrolled.vadjustment();
                let top = f64::from(bounds.y());
                let bottom = top + f64::from(bounds.height());
                if top < adj.value() {
                    adj.set_value(top);
                } else if bottom > adj.value() + adj.page_size() {
                    adj.set_value(bottom - adj.page_size());
                }
            }
            glib::ControlFlow::Break
        });
    }
}

/// Alinha os controles da linha (alça, caixa de marcar, botões) e a primeira
/// linha do texto pelo centro de uma faixa da altura do mais alto deles. Com o
/// texto numa linha só fica igual a centralizar tudo; com o texto expandido,
/// os controles continuam na altura da primeira linha. Chamado com o texto
/// recolhido e a linha já na janela (para o CSS valer na medição).
fn align_to_first_line(parts: &RowParts) {
    let height = |w: &gtk::Widget| w.measure(gtk::Orientation::Vertical, -1).1;
    let line = height(parts.label.upcast_ref());
    let band = parts.controls.iter().map(height).fold(line, i32::max);
    for control in &parts.controls {
        control.set_margin_top((band - height(control)) / 2);
    }
    parts.text_slot.set_margin_top((band - line) / 2);
}

/// Cartão mostrado sob o ponteiro enquanto uma linha é arrastada.
fn drag_preview(text: &str, width: i32) -> gtk::Widget {
    let handle = gtk::Image::from_icon_name("list-drag-handle-symbolic");
    handle.add_css_class("dim-label");
    let label = gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::End)
        .build();
    let card = gtk::Box::builder()
        .spacing(10)
        .width_request(width.max(120))
        .css_classes(["card", "drag-preview"])
        .build();
    card.append(&handle);
    card.append(&label);
    card.upcast()
}

/// Botão de ação da linha (alinhado ao topo: ver `align_to_first_line`).
fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .valign(gtk::Align::Start)
        .css_classes(["flat", "circular", "task-action"])
        .build()
}

fn modifier_mask() -> gdk::ModifierType {
    gdk::ModifierType::SHIFT_MASK
        | gdk::ModifierType::CONTROL_MASK
        | gdk::ModifierType::ALT_MASK
        | gdk::ModifierType::SUPER_MASK
        | gdk::ModifierType::META_MASK
}

fn has_modifiers(state: gdk::ModifierType) -> bool {
    state.intersects(modifier_mask())
}

/// Índice final (semântica de [`TaskList::move_pending`]: após remover a
/// origem) ao soltar a atividade que está em `from` acima (`after == false`)
/// ou abaixo da que está em `target`.
fn drop_index(from: usize, target: usize, after: bool) -> usize {
    let insert_at = target + usize::from(after);
    if insert_at > from { insert_at - 1 } else { insert_at }
}

/// Subtítulo do cabeçalho.
fn pending_summary(n: usize) -> String {
    match n {
        0 => "Tudo em dia".to_owned(),
        1 => "1 pendente".to_owned(),
        n => format!("{n} pendentes"),
    }
}

/// Toast de "Limpar".
fn removed_summary(n: usize) -> String {
    if n == 1 {
        "1 atividade removida".to_owned()
    } else {
        format!("{n} atividades removidas")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simula o resultado de soltar `from` sobre `target` numa lista 0..len.
    fn simulate(len: usize, from: usize, target: usize, after: bool) -> Vec<usize> {
        let mut v: Vec<usize> = (0..len).collect();
        let item = v.remove(from);
        v.insert(drop_index(from, target, after).min(v.len()), item);
        v
    }

    #[test]
    fn drop_index_moves_down() {
        // 0 solto abaixo de 2 -> [1, 2, 0, 3]
        assert_eq!(drop_index(0, 2, true), 2);
        assert_eq!(simulate(4, 0, 2, true), [1, 2, 0, 3]);
        // 0 solto acima de 2 -> [1, 0, 2, 3]
        assert_eq!(drop_index(0, 2, false), 1);
        assert_eq!(simulate(4, 0, 2, false), [1, 0, 2, 3]);
        // até o fim
        assert_eq!(simulate(4, 0, 3, true), [1, 2, 3, 0]);
    }

    #[test]
    fn drop_index_moves_up() {
        // 3 solto acima de 1 -> [0, 3, 1, 2]
        assert_eq!(drop_index(3, 1, false), 1);
        assert_eq!(simulate(4, 3, 1, false), [0, 3, 1, 2]);
        // 3 solto abaixo de 1 -> [0, 1, 3, 2]
        assert_eq!(drop_index(3, 1, true), 2);
        assert_eq!(simulate(4, 3, 1, true), [0, 1, 3, 2]);
        // até o início
        assert_eq!(simulate(4, 3, 0, false), [3, 0, 1, 2]);
    }

    #[test]
    fn drop_index_noop_positions() {
        // Sobre si mesma, ou nas bordas vizinhas: não muda.
        assert_eq!(drop_index(2, 2, false), 2);
        assert_eq!(drop_index(2, 2, true), 2);
        assert_eq!(drop_index(2, 1, true), 2);
        assert_eq!(drop_index(2, 3, false), 2);
    }

    #[test]
    fn drop_index_matches_brute_force() {
        for len in 1..6 {
            for from in 0..len {
                for target in 0..len {
                    for after in [false, true] {
                        let got = simulate(len, from, target, after);
                        // Esperado: inserir antes/depois de `target` na lista original.
                        let mut expected: Vec<Option<usize>> = (0..len).map(Some).collect();
                        let pos = target + usize::from(after);
                        expected.insert(pos, Some(usize::MAX));
                        let expected: Vec<usize> = expected
                            .into_iter()
                            .flatten()
                            .filter(|&x| x != from)
                            .map(|x| if x == usize::MAX { from } else { x })
                            .collect();
                        assert_eq!(got, expected, "len={len} from={from} target={target} after={after}");
                    }
                }
            }
        }
    }

    #[test]
    fn summaries() {
        assert_eq!(pending_summary(0), "Tudo em dia");
        assert_eq!(pending_summary(1), "1 pendente");
        assert_eq!(pending_summary(3), "3 pendentes");
        assert_eq!(removed_summary(1), "1 atividade removida");
        assert_eq!(removed_summary(4), "4 atividades removidas");
    }
}

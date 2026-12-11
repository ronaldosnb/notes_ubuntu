//! Diálogo de detalhes de uma atividade: `adw::Dialog` apresentado sobre a
//! janela principal (folha dentro da janela, não uma janela separada; nada de
//! popovers, que podem roubar o foco no Wayland).
//!
//! Fluxo de dados em mão única: o diálogo não altera o modelo. Cada interação
//! vira uma [`Action`] entregue ao dono (a janela), que a aplica pelo caminho
//! normal (salvar + reconstruir as listas) e depois chama [`DetailDialog::sync`]
//! com a atividade atualizada. `sync` só ajusta os widgets (sem emitir ações).
//! A descrição é a exceção: enquanto o diálogo está aberto o editor é a fonte
//! da verdade e é salvo com atraso (debounce) e ao fechar ([`DetailDialog::flush`]).

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, glib, pango};

use crate::desc_editor::DescriptionEditor;
use crate::model::{self, Priority, Task, TaskId};

/// Atraso para salvar a descrição depois da última alteração.
const DESCRIPTION_DEBOUNCE: Duration = Duration::from_millis(600);

/// Alteração pedida pelo usuário no diálogo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    SetDone(bool),
    SetTitle(String),
    SetPriority(Priority),
    /// `Some("AAAA-MM-DD")` ou `None` (sem prazo).
    SetDue(Option<String>),
    SetCategory(Option<String>),
    SetDescription(String),
    /// Excluir a atividade (o dono fecha o diálogo antes).
    Delete,
}

// ----- auxiliares puros --------------------------------------------------------

/// Classe CSS da bolinha de prioridade (ver `style.css`).
pub fn priority_class(priority: Priority) -> &'static str {
    match priority {
        Priority::Baixa => "priority-baixa",
        Priority::Media => "priority-media",
        Priority::Alta => "priority-alta",
    }
}

/// Bolinha colorida da prioridade.
pub fn priority_dot(priority: Priority) -> gtk::Box {
    gtk::Box::builder()
        .css_classes(["priority-dot", priority_class(priority)])
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build()
}

/// Dias desde 1970-01-01 (calendário gregoriano proléptico).
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Dica ao lado do prazo: "hoje", "amanhã" ou "atrasada" (`today` = data local).
pub fn due_hint(due: (i32, u32, u32), today: (i32, u32, u32)) -> Option<&'static str> {
    let diff = days_from_civil(due.0, due.1, due.2) - days_from_civil(today.0, today.1, today.2);
    match diff {
        0 => Some("hoje"),
        1 => Some("amanhã"),
        d if d < 0 => Some("atrasada"),
        _ => None,
    }
}

/// Texto do prazo e dica (só para pendentes: "atrasada" não importa numa
/// atividade concluída).
pub fn due_text(due: Option<&str>, done: bool, today: (i32, u32, u32)) -> (String, Option<&'static str>) {
    let Some(date) = due.and_then(model::parse_date) else {
        return ("Sem prazo".to_owned(), None);
    };
    let text = format!("{:02}/{:02}/{:04}", date.2, date.1, date.0);
    let hint = if done { None } else { due_hint(date, today) };
    (text, hint)
}

/// `AAAA-MM-DD` de uma data.
pub fn iso_date(year: i32, month: u32, day: u32) -> String {
    format!("{year:04}-{month:02}-{day:02}")
}

/// Data local de hoje.
fn today() -> (i32, u32, u32) {
    glib::DateTime::now_local()
        .map(|d| (d.year(), d.month() as u32, d.day_of_month() as u32))
        .unwrap_or((1970, 1, 1))
}

/// "dd/mm/aaaa às hh:mm" (hora local) de um instante Unix.
fn format_timestamp(ts: i64) -> Option<String> {
    let dt = glib::DateTime::from_unix_local(ts).ok()?;
    Some(format!(
        "{:02}/{:02}/{:04} às {:02}:{:02}",
        dt.day_of_month(),
        dt.month(),
        dt.year(),
        dt.hour(),
        dt.minute()
    ))
}

// ----- diálogo -------------------------------------------------------------------

/// Clonar é barato (mesmo diálogo).
#[derive(Clone)]
pub struct DetailDialog {
    inner: Rc<Inner>,
}

struct Inner {
    id: TaskId,
    dialog: adw::Dialog,
    toasts: adw::ToastOverlay,

    check: gtk::CheckButton,
    title_stack: gtk::Stack,
    title_label: gtk::Label,
    title_entry: gtk::Entry,
    editing_title: Cell<bool>,

    priority: adw::ToggleGroup,

    due_row: adw::ExpanderRow,
    due_value: gtk::Label,
    due_hint: gtk::Label,
    calendar: gtk::Calendar,
    due_remove: gtk::Button,

    category_entry: gtk::Entry,
    category_clear: gtk::Button,
    chips: gtk::FlowBox,
    chip_buttons: RefCell<Vec<(String, gtk::ToggleButton)>>,

    editor: DescriptionEditor,
    desc_timer: Cell<Option<glib::SourceId>>,
    desc_dirty: Cell<bool>,

    created_label: gtk::Label,
    completed_label: gtk::Label,

    /// Valores mostrados (para `sync` só mexer no que mudou).
    shown: RefCell<Option<Task>>,
    /// Enquanto `true`, sinais disparados por `sync` não viram ações.
    syncing: Cell<bool>,
    on_action: Box<dyn Fn(Action)>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(id) = self.desc_timer.take() {
            id.remove();
        }
    }
}

impl DetailDialog {
    /// `on_action`: chamado para cada alteração pedida pelo usuário.
    pub fn new(
        task: &Task,
        categories: &[String],
        images_dir: PathBuf,
        on_action: impl Fn(Action) + 'static,
    ) -> Self {
        // Cabeçalho: concluir + título (duplo clique edita).
        let check = gtk::CheckButton::builder()
            .valign(gtk::Align::Start)
            .tooltip_text("Concluir")
            .build();
        let title_label = gtk::Label::builder()
            .wrap(true)
            .wrap_mode(pango::WrapMode::WordChar)
            .xalign(0.0)
            .hexpand(true)
            .valign(gtk::Align::Start)
            .tooltip_text("Clique duas vezes para editar")
            .css_classes(["title-2", "detail-title"])
            .build();
        let title_entry = gtk::Entry::builder()
            .hexpand(true)
            .valign(gtk::Align::Start)
            .input_hints(gtk::InputHints::NO_EMOJI)
            .build();
        title_entry.update_property(&[gtk::accessible::Property::Label("Título da atividade")]);
        // Altura fixa (a maior entre título e entrada): começar/terminar a
        // edição não empurra o resto do diálogo.
        let title_stack = gtk::Stack::builder()
            .hhomogeneous(false)
            .vhomogeneous(true)
            .interpolate_size(false)
            .hexpand(true)
            .build();
        title_stack.add_child(&title_label);
        title_stack.add_child(&title_entry);
        title_stack.set_visible_child(&title_label);
        let header = gtk::Box::builder().spacing(12).build();
        header.append(&check);
        header.append(&title_stack);
        let header_group = adw::PreferencesGroup::new();
        header_group.add(&header);

        // Prioridade.
        let priority = adw::ToggleGroup::builder()
            .homogeneous(true)
            .hexpand(true)
            .build();
        for p in Priority::ALL {
            let content = gtk::Box::builder()
                .spacing(8)
                .halign(gtk::Align::Center)
                .build();
            content.append(&priority_dot(p));
            content.append(&gtk::Label::new(Some(p.label())));
            let toggle = adw::Toggle::builder()
                .name(priority_class(p))
                .tooltip(format!("Prioridade {}", p.label().to_lowercase()))
                .child(&content)
                .build();
            priority.add(toggle);
        }
        let priority_group = adw::PreferencesGroup::builder().title("Prioridade").build();
        priority_group.add(&priority);

        // Prazo: linha que revela um calendário embutido.
        let due_value = gtk::Label::new(None);
        let due_hint = gtk::Label::builder()
            .css_classes(["dim-label", "caption"])
            .visible(false)
            .build();
        let due_suffix = gtk::Box::builder()
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();
        due_suffix.append(&due_value);
        due_suffix.append(&due_hint);
        let due_row = adw::ExpanderRow::builder().title("Prazo").build();
        due_row.add_suffix(&due_suffix);
        let calendar = gtk::Calendar::builder().halign(gtk::Align::Center).build();
        scroll_page_over(&calendar);
        let due_remove = gtk::Button::builder()
            .label("Remover prazo")
            .halign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let due_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .build();
        due_box.append(&calendar);
        due_box.append(&due_remove);
        let due_inner = gtk::ListBoxRow::builder()
            .activatable(false)
            .selectable(false)
            .child(&due_box)
            .build();
        due_row.add_row(&due_inner);
        let due_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        due_list.append(&due_row);
        let due_group = adw::PreferencesGroup::new();
        due_group.add(&due_list);

        // Categoria: entrada (nova) + fichas das conhecidas.
        let category_entry = gtk::Entry::builder()
            .placeholder_text("Nova categoria…")
            .input_hints(gtk::InputHints::NO_EMOJI)
            .build();
        category_entry.update_property(&[gtk::accessible::Property::Label("Nova categoria")]);
        let chips = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(false)
            .column_spacing(6)
            .row_spacing(6)
            .min_children_per_line(1)
            .max_children_per_line(30)
            .visible(false)
            .build();
        let category_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .build();
        category_box.append(&category_entry);
        category_box.append(&chips);
        let category_clear = gtk::Button::builder()
            .icon_name("edit-clear-symbolic")
            .tooltip_text("Remover categoria")
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular"])
            .build();
        let category_group = adw::PreferencesGroup::builder()
            .title("Categoria")
            .header_suffix(&category_clear)
            .build();
        category_group.add(&category_box);

        // Descrição.
        let editor = DescriptionEditor::new(images_dir);
        let description_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["card", "description-card"])
            .overflow(gtk::Overflow::Hidden)
            .build();
        description_card.append(&editor.widget());
        let description_group = adw::PreferencesGroup::builder().title("Descrição").build();
        description_group.add(&description_card);

        // Rodapé: datas e excluir.
        let created_label = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim-label", "caption"])
            .build();
        let completed_label = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim-label", "caption"])
            .build();
        let dates = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_start(6)
            .build();
        dates.append(&created_label);
        dates.append(&completed_label);
        let delete_row = adw::ButtonRow::builder()
            .title("Excluir atividade")
            .start_icon_name("user-trash-symbolic")
            .build();
        // `add_css_class`: o construtor `css_classes` apagaria as classes
        // padrão da linha ("button", "activatable").
        delete_row.add_css_class("destructive-action");
        let delete_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        delete_list.append(&delete_row);
        let footer = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .build();
        footer.append(&dates);
        footer.append(&delete_list);
        let footer_group = adw::PreferencesGroup::new();
        footer_group.add(&footer);

        let page = adw::PreferencesPage::new();
        for group in [
            &header_group,
            &priority_group,
            &due_group,
            &category_group,
            &description_group,
            &footer_group,
        ] {
            page.add(group);
        }

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&page));
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&toolbar));

        let dialog = adw::Dialog::builder()
            .title("Detalhes")
            .content_width(460)
            .content_height(640)
            .child(&toasts)
            .build();

        let inner = Rc::new(Inner {
            id: task.id,
            dialog,
            toasts,
            check,
            title_stack,
            title_label,
            title_entry,
            editing_title: Cell::new(false),
            priority,
            due_row,
            due_value,
            due_hint,
            calendar,
            due_remove,
            category_entry,
            category_clear,
            chips,
            chip_buttons: RefCell::default(),
            editor,
            desc_timer: Cell::new(None),
            desc_dirty: Cell::new(false),
            created_label,
            completed_label,
            shown: RefCell::new(None),
            syncing: Cell::new(false),
            on_action: Box::new(on_action),
        });
        inner.editor.set_description(&task.description);
        inner.connect_signals(&delete_row);
        let this = Self { inner };
        this.sync(task, categories);
        this
    }

    pub fn id(&self) -> TaskId {
        self.inner.id
    }

    /// Mesmo diálogo?
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }

    pub fn present(&self, parent: &impl IsA<gtk::Widget>) {
        self.inner.dialog.present(Some(parent));
    }

    /// Salva o que estiver pendente (título em edição, descrição) e fecha.
    pub fn close(&self) {
        self.flush();
        self.inner.dialog.force_close();
    }

    /// Fecha sem salvar nada (a atividade não existe mais).
    pub fn discard(&self) {
        self.inner.cancel_desc_timer();
        self.inner.desc_dirty.set(false);
        self.inner.editing_title.set(false);
        self.inner.dialog.force_close();
    }

    /// Salva agora uma edição de título aberta e a descrição alterada.
    pub fn flush(&self) {
        self.inner.finish_title_edit(true, false);
        self.inner.flush_description();
    }

    /// Mostra um toast dentro do diálogo (o da janela fica atrás dele).
    pub fn add_toast(&self, toast: adw::Toast) {
        self.inner.toasts.add_toast(toast);
    }

    /// Chamado quando o diálogo se fecha (pelo usuário ou por [`close`](Self::close)).
    pub fn connect_closed(&self, f: impl Fn(&Self) + 'static) {
        let weak = Rc::downgrade(&self.inner);
        self.inner.dialog.connect_closed(move |_| {
            if let Some(inner) = weak.upgrade() {
                f(&DetailDialog { inner });
            }
        });
    }

    /// Repassa o aviso do editor (seletor de arquivos aberto/fechado).
    pub fn connect_external_dialog(&self, f: impl Fn(bool) + 'static) {
        self.inner.editor.connect_external_dialog(f);
    }

    /// Ajusta os widgets à atividade (depois de cada alteração no modelo).
    /// Não emite ações. A descrição não é recarregada: o editor é a fonte.
    pub fn sync(&self, task: &Task, categories: &[String]) {
        let inner = &self.inner;
        inner.syncing.set(true);
        let first = inner.shown.borrow().is_none();
        let done = task.completed_at.is_some();

        inner.check.set_active(done);
        inner
            .check
            .set_tooltip_text(Some(if done { "Marcar como pendente" } else { "Concluir" }));
        inner.check.update_property(&[gtk::accessible::Property::Label(&task.text)]);
        inner.title_label.set_label(&task.text);
        if done {
            inner.title_label.add_css_class("done");
            inner.title_label.add_css_class("dim-label");
        } else {
            inner.title_label.remove_css_class("done");
            inner.title_label.remove_css_class("dim-label");
        }

        inner
            .priority
            .set_active_name(Some(priority_class(task.priority)));

        let (text, hint) = due_text(task.due.as_deref(), done, today());
        inner.due_value.set_label(&text);
        if task.due.is_some() {
            inner.due_value.remove_css_class("dim-label");
        } else {
            inner.due_value.add_css_class("dim-label");
        }
        inner.due_hint.set_label(hint.unwrap_or_default());
        inner.due_hint.set_visible(hint.is_some());
        inner.due_remove.set_sensitive(task.due.is_some());
        let due_changed = first || inner.shown.borrow().as_ref().is_some_and(|s| s.due != task.due);
        if due_changed {
            // Só move o calendário quando o prazo muda (não desfaz a navegação
            // do usuário entre meses a cada salvamento da descrição).
            let (y, m, d) = task.due.as_deref().and_then(model::parse_date).unwrap_or_else(today);
            if let Ok(date) = glib::DateTime::from_local(y, m as i32, d as i32, 0, 0, 0.0) {
                inner.calendar.set_date(&date);
            }
        }

        inner.category_clear.set_visible(task.category.is_some());
        inner.sync_chips(categories, task.category.as_deref());

        inner.created_label.set_label(&match format_timestamp(task.created_at) {
            Some(t) => format!("Criada em {t}"),
            None => String::new(),
        });
        let completed = task.completed_at.and_then(format_timestamp);
        inner.completed_label.set_visible(completed.is_some());
        if let Some(t) = completed {
            inner.completed_label.set_label(&format!("Concluída em {t}"));
        }

        inner.shown.replace(Some(task.clone()));
        inner.syncing.set(false);
    }
}

impl Inner {
    fn emit(&self, action: Action) {
        (self.on_action)(action);
    }

    fn shown_task<R>(&self, f: impl FnOnce(&Task) -> R) -> Option<R> {
        self.shown.borrow().as_ref().map(f)
    }

    fn connect_signals(self: &Rc<Self>, delete_row: &adw::ButtonRow) {
        let weak = Rc::downgrade(self);

        self.check.connect_toggled(glib::clone!(
            #[strong]
            weak,
            move |check| {
                if let Some(inner) = weak.upgrade()
                    && !inner.syncing.get()
                {
                    inner.emit(Action::SetDone(check.is_active()));
                }
            }
        ));

        // Título: duplo clique (ou F2) edita.
        let double_click = gtk::GestureClick::new();
        double_click.connect_pressed(glib::clone!(
            #[strong]
            weak,
            move |gesture, n_press, _, _| {
                if n_press == 2 {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    if let Some(inner) = weak.upgrade() {
                        inner.start_title_edit();
                    }
                }
            }
        ));
        self.title_label.add_controller(double_click);

        let dialog_keys = gtk::EventControllerKey::new();
        dialog_keys.connect_key_pressed(glib::clone!(
            #[strong]
            weak,
            move |_, key, _, state| {
                if key == gdk::Key::F2 && !state.intersects(modifier_mask()) {
                    if let Some(inner) = weak.upgrade() {
                        inner.start_title_edit();
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        ));
        self.dialog.add_controller(dialog_keys);

        self.title_entry.connect_activate(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(inner) = weak.upgrade() {
                    inner.finish_title_edit(true, true);
                }
            }
        ));
        // Esc só cancela a edição (fase capture: antes do Esc do diálogo).
        let entry_keys = gtk::EventControllerKey::new();
        entry_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        entry_keys.connect_key_pressed(glib::clone!(
            #[strong]
            weak,
            move |_, key, _, state| {
                if key == gdk::Key::Escape && !state.intersects(modifier_mask()) {
                    if let Some(inner) = weak.upgrade()
                        && inner.editing_title.get()
                    {
                        inner.finish_title_edit(false, true);
                        return glib::Propagation::Stop;
                    }
                }
                glib::Propagation::Proceed
            }
        ));
        self.title_entry.add_controller(entry_keys);
        // Perder o foco salva (adiado: pode ser o próprio fim da edição).
        let entry_focus = gtk::EventControllerFocus::new();
        entry_focus.connect_leave(glib::clone!(
            #[strong]
            weak,
            move |_| {
                let weak = weak.clone();
                glib::idle_add_local_once(move || {
                    if let Some(inner) = weak.upgrade() {
                        inner.finish_title_edit(true, false);
                    }
                });
            }
        ));
        self.title_entry.add_controller(entry_focus);

        self.priority.connect_active_name_notify(glib::clone!(
            #[strong]
            weak,
            move |group| {
                let Some(inner) = weak.upgrade() else { return };
                if inner.syncing.get() {
                    return;
                }
                let name = group.active_name();
                if let Some(p) = Priority::ALL
                    .into_iter()
                    .find(|p| name.as_deref() == Some(priority_class(*p)))
                {
                    inner.emit(Action::SetPriority(p));
                }
            }
        ));

        self.calendar.connect_day_selected(glib::clone!(
            #[strong]
            weak,
            move |calendar| {
                let Some(inner) = weak.upgrade() else { return };
                if inner.syncing.get() {
                    return;
                }
                let date = calendar.date();
                let iso = iso_date(date.year(), date.month() as u32, date.day_of_month() as u32);
                if inner.shown_task(|t| t.due.as_deref() != Some(iso.as_str())) == Some(true) {
                    inner.emit(Action::SetDue(Some(iso)));
                }
            }
        ));
        self.due_remove.connect_clicked(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(inner) = weak.upgrade() {
                    inner.due_row.set_expanded(false);
                    inner.emit(Action::SetDue(None));
                }
            }
        ));

        self.category_entry.connect_activate(glib::clone!(
            #[strong]
            weak,
            move |entry| {
                let Some(inner) = weak.upgrade() else { return };
                let text = entry.text();
                if text.trim().is_empty() {
                    return;
                }
                entry.set_text("");
                inner.emit(Action::SetCategory(Some(text.to_string())));
            }
        ));
        self.category_clear.connect_clicked(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(inner) = weak.upgrade() {
                    inner.emit(Action::SetCategory(None));
                    // O botão some: o foco vai para a entrada.
                    inner.category_entry.grab_focus();
                }
            }
        ));

        self.editor.connect_changed(glib::clone!(
            #[strong]
            weak,
            move || {
                if let Some(inner) = weak.upgrade() {
                    inner.description_changed();
                }
            }
        ));
        self.editor.connect_error(glib::clone!(
            #[strong]
            weak,
            move |msg| {
                if let Some(inner) = weak.upgrade() {
                    let toast = adw::Toast::builder()
                        .title(msg)
                        .use_markup(false)
                        .timeout(5)
                        .build();
                    inner.toasts.add_toast(toast);
                }
            }
        ));

        delete_row.connect_activated(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(inner) = weak.upgrade() {
                    inner.emit(Action::Delete);
                }
            }
        ));
    }

    // ----- título ------------------------------------------------------------

    fn start_title_edit(&self) {
        if self.editing_title.replace(true) {
            return;
        }
        let text = self.shown_task(|t| t.text.clone()).unwrap_or_default();
        self.title_entry.set_text(&text);
        self.title_stack.set_visible_child(&self.title_entry);
        self.title_entry.grab_focus();
        self.title_entry.select_region(0, -1);
    }

    /// Termina a edição do título: salva (se `save` e o texto não é vazio nem
    /// igual) ou cancela. `refocus`: devolve o foco ao cabeçalho.
    fn finish_title_edit(&self, save: bool, refocus: bool) {
        if !self.editing_title.replace(false) {
            return;
        }
        let text = self.title_entry.text().to_string();
        let changed = self.shown_task(|t| t.text != text.trim()).unwrap_or(false);
        self.title_stack.set_visible_child(&self.title_label);
        if refocus {
            self.check.grab_focus();
        }
        if save && !text.trim().is_empty() && changed {
            self.emit(Action::SetTitle(text));
        }
    }

    // ----- descrição ---------------------------------------------------------

    fn cancel_desc_timer(&self) {
        if let Some(id) = self.desc_timer.take() {
            id.remove();
        }
    }

    fn description_changed(self: &Rc<Self>) {
        self.desc_dirty.set(true);
        self.cancel_desc_timer();
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(DESCRIPTION_DEBOUNCE, move || {
            if let Some(inner) = weak.upgrade() {
                // Já disparou: não pode mais ser removido.
                inner.desc_timer.take();
                inner.flush_description();
            }
        });
        self.desc_timer.set(Some(id));
    }

    fn flush_description(&self) {
        self.cancel_desc_timer();
        if self.desc_dirty.replace(false) {
            self.emit(Action::SetDescription(self.editor.description()));
        }
    }

    // ----- categorias --------------------------------------------------------

    /// Recria as fichas só quando a lista de categorias muda (não destrói a
    /// ficha que acabou de receber o clique); senão só marca a atual.
    fn sync_chips(self: &Rc<Self>, categories: &[String], current: Option<&str>) {
        let same = {
            let chips = self.chip_buttons.borrow();
            chips.len() == categories.len()
                && chips.iter().zip(categories).all(|((name, _), c)| name == c)
        };
        if !same {
            self.chips.remove_all();
            let mut chips = Vec::with_capacity(categories.len());
            for name in categories {
                let button = gtk::ToggleButton::builder()
                    .label(name.as_str())
                    .css_classes(["category-chip"])
                    .build();
                let weak = Rc::downgrade(self);
                let chip_name = name.clone();
                button.connect_clicked(move |_| {
                    let Some(inner) = weak.upgrade() else { return };
                    if inner.syncing.get() {
                        return;
                    }
                    let active = inner
                        .shown_task(|t| t.category.as_deref() == Some(chip_name.as_str()))
                        .unwrap_or(false);
                    let next = (!active).then(|| chip_name.clone());
                    inner.emit(Action::SetCategory(next));
                });
                let child = gtk::FlowBoxChild::builder()
                    .focusable(false)
                    .child(&button)
                    .build();
                self.chips.append(&child);
                chips.push((name.clone(), button));
            }
            self.chip_buttons.replace(chips);
            self.chips.set_visible(!categories.is_empty());
        }
        for (name, button) in self.chip_buttons.borrow().iter() {
            let active = current == Some(name.as_str());
            button.set_active(active);
            button.set_tooltip_text(Some(if active {
                "Remover categoria"
            } else {
                "Usar esta categoria"
            }));
        }
    }
}

/// A roda do mouse sobre `widget` rola a página (o `gtk::Calendar` a usaria
/// para trocar de mês, prendendo a rolagem do diálogo; os meses continuam nas
/// setas).
fn scroll_page_over(widget: &impl IsA<gtk::Widget>) {
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
    scroll.connect_scroll(|controller, _, dy| {
        let Some(scrolled) = controller
            .widget()
            .and_then(|w| w.ancestor(gtk::ScrolledWindow::static_type()))
            .and_downcast::<gtk::ScrolledWindow>()
        else {
            return glib::Propagation::Proceed;
        };
        let adj = scrolled.vadjustment();
        // Mesmo passo do `GtkScrolledWindow` para a roda; pixels no touchpad.
        let step = match controller.unit() {
            gdk::ScrollUnit::Wheel => adj.page_size().powf(2.0 / 3.0),
            _ => 1.0,
        };
        adj.set_value(adj.value() + dy * step);
        glib::Propagation::Stop
    });
    widget.add_controller(scroll);
}

fn modifier_mask() -> gdk::ModifierType {
    gdk::ModifierType::SHIFT_MASK
        | gdk::ModifierType::CONTROL_MASK
        | gdk::ModifierType::ALT_MASK
        | gdk::ModifierType::SUPER_MASK
        | gdk::ModifierType::META_MASK
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: (i32, u32, u32) = (2026, 12, 11);

    #[test]
    fn days_from_civil_matches_known_dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(1970, 1, 2), 1);
        assert_eq!(days_from_civil(1969, 12, 31), -1);
        assert_eq!(days_from_civil(2000, 3, 1) - days_from_civil(2000, 2, 28), 2);
        assert_eq!(days_from_civil(2026, 1, 1) - days_from_civil(2025, 12, 31), 1);
    }

    #[test]
    fn hint_today_tomorrow_overdue() {
        assert_eq!(due_hint((2026, 12, 11), TODAY), Some("hoje"));
        assert_eq!(due_hint((2026, 12, 12), TODAY), Some("amanhã"));
        assert_eq!(due_hint((2026, 12, 10), TODAY), Some("atrasada"));
        assert_eq!(due_hint((2025, 1, 1), TODAY), Some("atrasada"));
        assert_eq!(due_hint((2026, 12, 13), TODAY), None);
        assert_eq!(due_hint((2027, 1, 1), TODAY), None);
    }

    #[test]
    fn hint_across_month_and_year_boundaries() {
        assert_eq!(due_hint((2027, 1, 1), (2026, 12, 31)), Some("amanhã"));
        assert_eq!(due_hint((2026, 3, 1), (2026, 2, 28)), Some("amanhã"));
        assert_eq!(due_hint((2028, 2, 29), (2028, 2, 28)), Some("amanhã"));
        assert_eq!(due_hint((2028, 3, 1), (2028, 2, 28)), None);
        assert_eq!(due_hint((2026, 12, 31), (2027, 1, 1)), Some("atrasada"));
    }

    #[test]
    fn due_text_formats_and_hides_hint_when_done() {
        assert_eq!(due_text(None, false, TODAY), ("Sem prazo".to_owned(), None));
        assert_eq!(
            due_text(Some("2026-12-12"), false, TODAY),
            ("12/12/2026".to_owned(), Some("amanhã"))
        );
        assert_eq!(
            due_text(Some("2026-01-05"), false, TODAY),
            ("05/01/2026".to_owned(), Some("atrasada"))
        );
        assert_eq!(due_text(Some("2026-01-05"), true, TODAY), ("05/01/2026".to_owned(), None));
        assert_eq!(due_text(Some("2030-06-01"), false, TODAY), ("01/06/2030".to_owned(), None));
        // Inválida (não deveria acontecer: o modelo valida): como sem prazo.
        assert_eq!(due_text(Some("2026-02-30"), false, TODAY), ("Sem prazo".to_owned(), None));
    }

    #[test]
    fn iso_date_round_trips_with_model() {
        let iso = iso_date(2026, 3, 7);
        assert_eq!(iso, "2026-03-07");
        assert_eq!(model::parse_date(&iso), Some((2026, 3, 7)));
    }

    #[test]
    fn priority_classes_are_distinct() {
        assert_eq!(priority_class(Priority::Baixa), "priority-baixa");
        assert_eq!(priority_class(Priority::Media), "priority-media");
        assert_eq!(priority_class(Priority::Alta), "priority-alta");
        assert_eq!(priority_class(Priority::default()), "priority-baixa");
    }
}

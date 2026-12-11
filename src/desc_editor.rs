//! Editor da descrição de uma atividade: texto com imagens embutidas.
//!
//! CONTRATO (usado por `detail.rs`): `new`, `widget`, `set_description`,
//! `description`, `grab_focus`, `connect_changed`, `connect_external_dialog`,
//! `connect_error` e `insert_image_files`.
//!
//! Cada imagem é um `gtk::TextChildAnchor` (um "caractere" do buffer, então
//! Backspace/Delete a removem) com um `gtk::Picture` (ou um aviso de imagem
//! ausente) preso a ele; `Inner::images` guarda o nome do arquivo de cada
//! âncora para serializar. O buffer é exatamente a descrição com cada token
//! `![imagem](<nome>)` trocado pela âncora, então carregar e salvar sem
//! editar devolve a mesma string. Edições do usuário que deixariam uma imagem
//! colada a texto na mesma linha são corrigidas ao fim da ação (veja
//! [`Inner::fix_layout`]); de qualquer forma a serialização sempre põe cada
//! imagem na sua própria linha.
//!
//! Imagens entram de três jeitos: colar (Ctrl+V: imagem ou arquivos copiados),
//! arrastar arquivos (ou uma imagem) para o texto e o botão "Adicionar imagem".
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::images::{self, Segment};

type Callback<T> = RefCell<Vec<Box<dyn Fn(T)>>>;

/// Altura máxima de uma imagem no editor (px).
const MAX_IMAGE_HEIGHT: i32 = 360;
/// Largura usada antes de o editor ter tamanho (primeira alocação).
const FALLBACK_WIDTH: i32 = 320;
/// Margem interna da área de texto.
const VIEW_MARGIN: i32 = 8;
const PLACEHOLDER: &str = "Adicione uma descrição…";
/// Depois de abrir uma imagem no visualizador, por quanto tempo ainda
/// considerar que há um "diálogo externo" (o visualizador pega o foco).
const VIEWER_GRACE: Duration = Duration::from_millis(1500);
const OBJECT_REPLACEMENT: char = '\u{FFFC}';
const CSS: &str = ".desc-editor-image { border-radius: 6px; }";

/// Clonar é barato (mesmo editor).
#[derive(Clone)]
pub struct DescriptionEditor {
    inner: Rc<Inner>,
}

struct Inner {
    root: gtk::Box,
    view: gtk::TextView,
    placeholder: gtk::Label,
    images_dir: PathBuf,
    /// Enquanto `true`, alterações programáticas não disparam `changed`.
    loading: Cell<bool>,
    /// Alterações feitas pelo próprio editor (inserir imagem, correções):
    /// não são registradas como edições do usuário a corrigir.
    internal: Cell<bool>,
    /// Dentro de `begin_user_action`/`end_user_action` (mais externo).
    in_user_action: Cell<bool>,
    /// Houve alteração dentro da ação atual (dispara `changed` no fim).
    dirty: Cell<bool>,
    /// Edições do usuário na ação atual.
    edits: Cell<u32>,
    /// Última remoção da ação atual: (posição, era só um `\n`, foi Backspace).
    last_delete: Cell<Option<(i32, bool, bool)>>,
    /// Nome do arquivo de cada imagem do buffer.
    images: RefCell<HashMap<gtk::TextChildAnchor, ImageEntry>>,
    /// Largura disponível para as imagens (0 = ainda sem tamanho).
    avail_width: Cell<i32>,
    resize_scheduled: Cell<bool>,
    changed: Callback<()>,
    external_dialog: Callback<bool>,
    error: Callback<String>,
}

struct ImageEntry {
    name: String,
    /// `None` quando o arquivo não existe ou não abre (aviso no lugar).
    picture: Option<ShownImage>,
}

struct ShownImage {
    picture: gtk::Picture,
    width: i32,
    height: i32,
}

impl DescriptionEditor {
    /// `images_dir`: pasta das imagens (`images::images_dir(&data_file)`).
    pub fn new(images_dir: PathBuf) -> Self {
        install_css();
        let view = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .accepts_tab(false)
            .top_margin(VIEW_MARGIN)
            .bottom_margin(VIEW_MARGIN)
            .left_margin(VIEW_MARGIN)
            .right_margin(VIEW_MARGIN)
            .hexpand(true)
            .vexpand(true)
            .build();
        // O histórico do GtkTextBuffer não sabe refazer âncoras (voltaria um
        // U+FFFC solto no texto); desfazer não é necessário aqui.
        view.buffer().set_enable_undo(false);
        view.update_property(&[gtk::accessible::Property::Label("Descrição")]);

        let placeholder = gtk::Label::builder()
            .label(PLACEHOLDER)
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
            .margin_top(VIEW_MARGIN)
            .margin_start(VIEW_MARGIN)
            .can_target(false)
            .css_classes(["dim-label"])
            .build();
        // Só para saber a largura disponível (sinal `resize`).
        let probe = gtk::DrawingArea::builder().can_target(false).build();

        // O GtkTextView exige como largura mínima a dos filhos (as imagens),
        // o que impediria o editor de encolher depois de ajustar as imagens a
        // uma largura maior; `WidthClamp` não repassa essa largura mínima.
        let clamp = WidthClamp::new(&view);

        let overlay = gtk::Overlay::builder().child(&clamp).build();
        overlay.add_overlay(&placeholder);
        overlay.add_overlay(&probe);

        let add_button = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("insert-image-symbolic")
                    .label("Adicionar imagem")
                    .build(),
            )
            .tooltip_text("Adicionar imagem (também dá para colar com Ctrl+V ou arrastar)")
            .halign(gtk::Align::Start)
            .focus_on_click(false)
            .css_classes(["flat"])
            .build();

        let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
        root.append(&overlay);
        root.append(&add_button);

        let inner = Rc::new(Inner {
            root,
            view,
            placeholder,
            images_dir,
            loading: Cell::new(false),
            internal: Cell::new(false),
            in_user_action: Cell::new(false),
            dirty: Cell::new(false),
            edits: Cell::new(0),
            last_delete: Cell::new(None),
            images: RefCell::default(),
            avail_width: Cell::new(0),
            resize_scheduled: Cell::new(false),
            changed: RefCell::default(),
            external_dialog: RefCell::default(),
            error: RefCell::default(),
        });
        Inner::connect_buffer(&inner);
        Inner::connect_paste(&inner);
        Inner::connect_drop(&inner);

        let weak = Rc::downgrade(&inner);
        probe.connect_resize(move |_, width, _| {
            if let Some(inner) = weak.upgrade() {
                inner.width_changed(width);
            }
        });
        let weak = Rc::downgrade(&inner);
        add_button.connect_clicked(move |_| {
            if let Some(inner) = weak.upgrade() {
                Inner::choose_files(&inner);
            }
        });
        Self { inner }
    }

    /// Widget raiz (área de texto + controles do editor). Não inclui
    /// `ScrolledWindow`: quem usa cuida da rolagem.
    pub fn widget(&self) -> gtk::Widget {
        self.inner.root.clone().upcast()
    }

    /// Carrega uma descrição (formato de `images::parse_description`). Não
    /// dispara `changed`.
    pub fn set_description(&self, description: &str) {
        let inner = &self.inner;
        let buffer = inner.view.buffer();
        inner.loading.set(true);
        buffer.set_text("");
        inner.images.borrow_mut().clear();
        let mut iter = buffer.end_iter();
        for run in runs_from_segments(&images::parse_description(description)) {
            match run {
                Run::Text(text) => buffer.insert(&mut iter, &text),
                Run::Image(name) => {
                    let anchor = buffer.create_child_anchor(&mut iter);
                    let texture = inner.load_texture(&name);
                    inner.attach_image(&anchor, name, texture);
                }
            }
        }
        buffer.place_cursor(&buffer.start_iter());
        inner.loading.set(false);
        inner.dirty.set(false);
        inner.edits.set(0);
        inner.last_delete.set(None);
        inner.update_placeholder();
    }

    /// Descrição atual (formato de `images::compose_description`).
    pub fn description(&self) -> String {
        compose_runs(&self.inner.runs())
    }

    /// Dá o foco do teclado à área de texto.
    pub fn grab_focus(&self) {
        self.inner.view.grab_focus();
    }

    /// Importa os arquivos de imagem `paths` e os insere no cursor (o mesmo
    /// caminho do botão e do arrastar). Erros vão para `connect_error`.
    pub fn insert_image_files(&self, paths: &[PathBuf]) {
        let files: Vec<gio::File> = paths.iter().map(gio::File::for_path).collect();
        self.inner.import_files(&files);
    }

    /// Chamado após cada alteração feita pelo usuário (texto ou imagem).
    pub fn connect_changed(&self, f: impl Fn() + 'static) {
        self.inner.changed.borrow_mut().push(Box::new(move |()| f()));
    }

    /// Chamado com `true` ao abrir um diálogo externo (seletor de arquivos,
    /// visualizador de imagens) e `false` ao fechá-lo, para a janela não se
    /// ocultar por perder o foco.
    pub fn connect_external_dialog(&self, f: impl Fn(bool) + 'static) {
        self.inner.external_dialog.borrow_mut().push(Box::new(f));
    }

    /// Mensagem de erro para o usuário (ex.: imagem grande demais); quem usa
    /// mostra um toast.
    pub fn connect_error(&self, f: impl Fn(&str) + 'static) {
        self.inner
            .error
            .borrow_mut()
            .push(Box::new(move |msg: String| f(&msg)));
    }
}

impl Inner {
    // ----- sinais --------------------------------------------------------------

    fn emit_changed(&self) {
        for f in self.changed.borrow().iter() {
            f(());
        }
    }

    fn emit_external_dialog(&self, open: bool) {
        for f in self.external_dialog.borrow().iter() {
            f(open);
        }
    }

    fn emit_error(&self, message: String) {
        for f in self.error.borrow().iter() {
            f(message.clone());
        }
    }

    fn connect_buffer(this: &Rc<Self>) {
        let buffer = this.view.buffer();

        let weak = Rc::downgrade(this);
        buffer.connect_changed(move |_| {
            let Some(inner) = weak.upgrade() else { return };
            inner.update_placeholder();
            if inner.loading.get() {
                return;
            }
            if inner.in_user_action.get() {
                inner.dirty.set(true);
            } else {
                inner.emit_changed();
            }
        });

        // `begin-user-action`/`end-user-action` só são emitidos na ação mais
        // externa. Digitar, apagar, colar e arrastar texto são ações.
        let weak = Rc::downgrade(this);
        buffer.connect_begin_user_action(move |_| {
            let Some(inner) = weak.upgrade() else { return };
            inner.in_user_action.set(true);
            inner.dirty.set(false);
            inner.edits.set(0);
            inner.last_delete.set(None);
        });

        let weak = Rc::downgrade(this);
        buffer.connect_end_user_action(move |_| {
            let Some(inner) = weak.upgrade() else { return };
            if !inner.loading.get() && inner.edits.get() > 0 {
                inner.fix_layout();
            }
            inner.in_user_action.set(false);
            inner.edits.set(0);
            inner.last_delete.set(None);
            if inner.dirty.replace(false) && !inner.loading.get() {
                inner.emit_changed();
            }
        });

        let weak = Rc::downgrade(this);
        buffer.connect_insert_text(move |_, _, _| {
            if let Some(inner) = weak.upgrade()
                && inner.tracking_edits()
            {
                inner.edits.set(inner.edits.get() + 1);
            }
        });

        let weak = Rc::downgrade(this);
        buffer.connect_delete_range(move |buffer, start, end| {
            let Some(inner) = weak.upgrade() else { return };
            if !inner.tracking_edits() {
                return;
            }
            inner.edits.set(inner.edits.get() + 1);
            let single_newline = end.offset() - start.offset() == 1 && start.char() == '\n';
            let backspace = buffer.cursor_position() == end.offset();
            inner
                .last_delete
                .set(Some((start.offset(), single_newline, backspace)));
        });
    }

    fn tracking_edits(&self) -> bool {
        self.in_user_action.get() && !self.internal.get() && !self.loading.get()
    }

    fn update_placeholder(&self) {
        self.placeholder
            .set_visible(self.view.buffer().char_count() == 0);
    }

    // ----- conteúdo ------------------------------------------------------------

    /// O buffer como sequência de texto e imagens (âncoras desconhecidas são
    /// ignoradas; um U+FFFC digitado continua texto).
    fn runs(&self) -> Vec<Run> {
        let buffer = self.view.buffer();
        let (start, end) = buffer.bounds();
        let slice = buffer.slice(&start, &end, true);
        let images = self.images.borrow();
        let mut runs = Vec::new();
        let mut text = String::new();
        for (offset, ch) in slice.chars().enumerate() {
            if ch == OBJECT_REPLACEMENT
                && let Some(anchor) = buffer.iter_at_offset(offset as i32).child_anchor()
            {
                if let Some(entry) = images.get(&anchor) {
                    if !text.is_empty() {
                        runs.push(Run::Text(std::mem::take(&mut text)));
                    }
                    runs.push(Run::Image(entry.name.clone()));
                }
                continue;
            }
            text.push(ch);
        }
        if !text.is_empty() {
            runs.push(Run::Text(text));
        }
        runs
    }

    fn neighbor_at(iter: &gtk::TextIter) -> Neighbor {
        if iter.is_end() {
            Neighbor::Edge
        } else if iter.child_anchor().is_some() {
            Neighbor::Image
        } else if iter.char() == '\n' {
            Neighbor::Newline
        } else {
            Neighbor::Text
        }
    }

    fn neighbor_before(iter: &gtk::TextIter) -> Neighbor {
        let mut prev = *iter;
        if prev.backward_char() {
            Self::neighbor_at(&prev)
        } else {
            Neighbor::Edge
        }
    }

    /// Ao fim de uma ação do usuário: aplica a regra do Backspace/Delete sobre
    /// a quebra de linha de uma imagem e garante que nenhuma imagem divida a
    /// linha com texto ou com outra imagem (insere `\n`, mantendo o cursor do
    /// lado do texto). Não muda a serialização, a não ser quando remove a
    /// imagem.
    fn fix_layout(&self) {
        let buffer = self.view.buffer();
        self.internal.set(true);

        if self.edits.get() == 1
            && let Some((offset, true, backspace)) = self.last_delete.get()
        {
            let at = buffer.iter_at_offset(offset);
            let fix = newline_delete_fix(
                Self::neighbor_before(&at),
                Self::neighbor_at(&at),
                backspace,
            );
            let range = match fix {
                Some(Side::Before) => Some((offset - 1, offset)),
                Some(Side::After) => Some((offset, offset + 1)),
                None => None,
            };
            if let Some((a, b)) = range {
                let mut a = buffer.iter_at_offset(a);
                let mut b = buffer.iter_at_offset(b);
                buffer.delete(&mut a, &mut b);
            }
        }

        // Cada correção desloca posições: recomeça até não haver mais nenhuma.
        let limit = 2 * self.images.borrow().len() + 2;
        for _ in 0..limit {
            let mut fix = None;
            let anchors: Vec<gtk::TextChildAnchor> = self.images.borrow().keys().cloned().collect();
            for anchor in anchors.iter().filter(|a| !a.is_deleted()) {
                let at = buffer.iter_at_child_anchor(anchor);
                let mut after = at;
                after.forward_char();
                let (before, after_needed) =
                    image_newlines(Self::neighbor_before(&at), Self::neighbor_at(&after));
                if before {
                    // Texto (ou imagem) antes: cursor fica no fim do texto.
                    fix = Some((at.offset(), Self::neighbor_before(&at) == Neighbor::Text));
                    break;
                }
                if after_needed {
                    fix = Some((after.offset(), false));
                    break;
                }
            }
            let Some((offset, keep_cursor_before)) = fix else { break };
            let cursor = buffer.cursor_position();
            let mut iter = buffer.iter_at_offset(offset);
            buffer.insert(&mut iter, "\n");
            let cursor = match cursor.cmp(&offset) {
                std::cmp::Ordering::Less => cursor,
                std::cmp::Ordering::Equal if keep_cursor_before => cursor,
                _ => cursor + 1,
            };
            buffer.place_cursor(&buffer.iter_at_offset(cursor));
        }
        self.internal.set(false);
        self.prune_images();
    }

    /// Esquece as âncoras que já saíram do buffer.
    fn prune_images(&self) {
        self.images.borrow_mut().retain(|anchor, _| !anchor.is_deleted());
    }

    // ----- imagens -------------------------------------------------------------

    fn load_texture(&self, name: &str) -> Option<gdk::Texture> {
        let path = images::image_path(&self.images_dir, name)?;
        if !path.is_file() {
            return None;
        }
        gdk::Texture::from_filename(&path).ok()
    }

    fn image_max_width(&self) -> i32 {
        match self.avail_width.get() {
            0 => FALLBACK_WIDTH,
            w => w,
        }
    }

    /// Cria o widget da imagem (ou do aviso de imagem ausente) e o prende à
    /// âncora.
    fn attach_image(
        self: &Rc<Self>,
        anchor: &gtk::TextChildAnchor,
        name: String,
        texture: Option<gdk::Texture>,
    ) {
        let (widget, shown): (gtk::Widget, _) = match texture {
            Some(texture) => {
                let (width, height) = (texture.width(), texture.height());
                let picture = gtk::Picture::builder()
                    .paintable(&texture)
                    .can_shrink(true)
                    .content_fit(gtk::ContentFit::Contain)
                    .overflow(gtk::Overflow::Hidden)
                    .css_classes(["desc-editor-image"])
                    .tooltip_text("Abrir imagem")
                    .alternative_text("Imagem")
                    .build();
                picture.set_cursor_from_name(Some("pointer"));
                let (w, h) = fit_size(width, height, self.image_max_width(), MAX_IMAGE_HEIGHT);
                picture.set_size_request(w, h);
                let click = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).build();
                let weak = Rc::downgrade(self);
                let file = name.clone();
                // Reivindicar já no pressionar: o GtkTextView não move o
                // cursor nem começa uma seleção/arrasto por baixo da imagem.
                click.connect_pressed(|gesture, _, _, _| {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                });
                click.connect_released(move |_, _, _, _| {
                    if let Some(inner) = weak.upgrade() {
                        Inner::open_image(&inner, &file);
                    }
                });
                picture.add_controller(click);
                let shown = ShownImage { picture: picture.clone(), width, height };
                (picture.upcast(), Some(shown))
            }
            None => {
                let missing = gtk::Box::builder()
                    .spacing(6)
                    .css_classes(["dim-label"])
                    .tooltip_text("Imagem não encontrada")
                    .build();
                missing.append(&gtk::Image::from_icon_name("image-missing-symbolic"));
                // O GtkTextView dá aos filhos o tamanho mínimo: reserva a
                // largura do nome (nomes gerados têm ~25 caracteres).
                let chars = name.chars().count().min(40) as i32;
                missing.append(
                    &gtk::Label::builder()
                        .label(&name)
                        .width_chars(chars)
                        .max_width_chars(chars)
                        .ellipsize(gtk::pango::EllipsizeMode::Middle)
                        .build(),
                );
                (missing.upcast(), None)
            }
        };
        self.view.add_child_at_anchor(&widget, anchor);
        self.images
            .borrow_mut()
            .insert(anchor.clone(), ImageEntry { name, picture: shown });
    }

    fn width_changed(self: &Rc<Self>, width: i32) {
        // Margens da área de texto e uma folga para não provocar rolagem.
        let avail = (width - 2 * VIEW_MARGIN - 4).max(16);
        if avail == self.avail_width.get() || self.resize_scheduled.get() {
            if avail != self.avail_width.get() {
                self.avail_width.set(avail);
            }
            return;
        }
        self.avail_width.set(avail);
        // Mudar tamanhos durante a alocação não é permitido: fica para depois.
        self.resize_scheduled.set(true);
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(inner) = weak.upgrade() {
                inner.resize_scheduled.set(false);
                inner.resize_images();
            }
        });
    }

    fn resize_images(&self) {
        let max_width = self.image_max_width();
        for entry in self.images.borrow().values() {
            if let Some(shown) = &entry.picture {
                let (w, h) = fit_size(shown.width, shown.height, max_width, MAX_IMAGE_HEIGHT);
                if shown.picture.size_request() != (w, h) {
                    shown.picture.set_size_request(w, h);
                }
            }
        }
    }

    /// Insere imagens já importadas no cursor, cada uma na sua linha, com o
    /// cursor depois da última. Uma única alteração (`changed` uma vez).
    fn insert_images(self: &Rc<Self>, imported: Vec<(String, gdk::Texture)>) {
        if imported.is_empty() {
            return;
        }
        let buffer = self.view.buffer();
        buffer.begin_user_action();
        self.internal.set(true);
        buffer.delete_selection(true, self.view.is_editable());
        for (name, texture) in imported {
            let mut iter = buffer.iter_at_mark(&buffer.get_insert());
            let (before, after) =
                image_newlines(Self::neighbor_before(&iter), Self::neighbor_at(&iter));
            if before {
                buffer.insert(&mut iter, "\n");
            }
            let anchor = buffer.create_child_anchor(&mut iter);
            if after {
                buffer.insert(&mut iter, "\n");
            }
            // Logo depois da imagem; se ela dividiu uma linha, no início do
            // resto da linha (digitar continua aquele texto).
            buffer.place_cursor(&iter);
            self.attach_image(&anchor, name, Some(texture));
        }
        self.internal.set(false);
        buffer.end_user_action();
        self.view.grab_focus();
        self.view.scroll_mark_onscreen(&buffer.get_insert());
    }

    /// Importa arquivos locais para a pasta das imagens e insere os que deram
    /// certo; cada falha vira uma mensagem de erro.
    fn import_files(self: &Rc<Self>, files: &[gio::File]) {
        let mut imported = Vec::new();
        for file in files {
            let label = file
                .basename()
                .map(|b| b.to_string_lossy().into_owned())
                .unwrap_or_else(|| file.uri().to_string());
            let Some(path) = file.path() else {
                self.emit_error(format!(
                    "Não foi possível adicionar “{label}”: só arquivos locais são aceitos"
                ));
                continue;
            };
            match self.import_path(&path) {
                Ok(item) => imported.push(item),
                Err(message) => self.emit_error(message),
            }
        }
        self.insert_images(imported);
    }

    fn import_path(&self, path: &Path) -> Result<(String, gdk::Texture), String> {
        let label = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let name = images::import_image_file(&self.images_dir, path)
            .map_err(|e| import_error_message(&e, Some(&label)))?;
        let texture = self.load_texture(&name).ok_or_else(|| {
            format!("Não foi possível adicionar “{label}”: não é uma imagem válida")
        })?;
        Ok((name, texture))
    }

    fn import_texture(self: &Rc<Self>, texture: gdk::Texture) {
        let bytes = texture.save_to_png_bytes();
        match images::import_image_bytes(&self.images_dir, &bytes, "png") {
            Ok(name) => self.insert_images(vec![(name, texture)]),
            Err(e) => self.emit_error(import_error_message(&e, None)),
        }
    }

    // ----- colar, arrastar, botão, abrir ----------------------------------------

    fn connect_paste(this: &Rc<Self>) {
        let weak = Rc::downgrade(this);
        this.view.connect_paste_clipboard(move |view| {
            let Some(inner) = weak.upgrade() else { return };
            let clipboard = view.clipboard();
            let formats = clipboard.formats().union_deserialize_types();
            if formats.contains_type(gdk::FileList::static_type()) {
                view.stop_signal_emission_by_name("paste-clipboard");
                let weak = Rc::downgrade(&inner);
                glib::spawn_future_local(async move {
                    let value = clipboard
                        .read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT)
                        .await;
                    let Some(inner) = weak.upgrade() else { return };
                    let files = value
                        .ok()
                        .and_then(|v| v.get::<gdk::FileList>().ok())
                        .map(|list| list.files())
                        .unwrap_or_default();
                    let local: Vec<gio::File> =
                        files.into_iter().filter(|f| f.path().is_some()).collect();
                    if local.is_empty() {
                        // Nada importável (ex.: só links): cola como texto.
                        inner.view.buffer().paste_clipboard(
                            &clipboard,
                            None,
                            inner.view.is_editable(),
                        );
                    } else {
                        inner.import_files(&local);
                    }
                });
            } else if formats.contains_type(gdk::Texture::static_type()) {
                view.stop_signal_emission_by_name("paste-clipboard");
                let weak = Rc::downgrade(&inner);
                glib::spawn_future_local(async move {
                    let texture = clipboard.read_texture_future().await;
                    let Some(inner) = weak.upgrade() else { return };
                    match texture {
                        Ok(Some(texture)) => inner.import_texture(texture),
                        _ => inner.emit_error("Não foi possível colar a imagem".to_owned()),
                    }
                });
            }
        });
    }

    fn connect_drop(this: &Rc<Self>) {
        let target = gtk::DropTarget::new(glib::Type::INVALID, gdk::DragAction::COPY);
        target.set_types(&[
            gdk::FileList::static_type(),
            gio::File::static_type(),
            gdk::Texture::static_type(),
        ]);
        // Antes do alvo de texto do próprio GtkTextView.
        target.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(this);
        target.connect_drop(move |_, value, x, y| {
            let Some(inner) = weak.upgrade() else { return false };
            inner.hide_drag_caret();
            inner.drop_value(value, x, y)
        });
        let weak = Rc::downgrade(this);
        target.connect_leave(move |_| {
            if let Some(inner) = weak.upgrade() {
                inner.hide_drag_caret();
            }
        });
        this.view.add_controller(target);
    }

    /// Solta `value` (lista de arquivos, arquivo ou imagem) no ponto `x`, `y`
    /// da área de texto.
    fn drop_value(self: &Rc<Self>, value: &glib::Value, x: f64, y: f64) -> bool {
        let files = if let Ok(list) = value.get::<gdk::FileList>() {
            list.files()
        } else if let Ok(file) = value.get::<gio::File>() {
            vec![file]
        } else if let Ok(texture) = value.get::<gdk::Texture>() {
            self.place_cursor_at(x, y);
            self.import_texture(texture);
            return true;
        } else {
            return false;
        };
        if files.is_empty() {
            return false;
        }
        self.place_cursor_at(x, y);
        self.import_files(&files);
        true
    }

    /// O alvo de texto do próprio GtkTextView também acompanha o arrasto de
    /// arquivos (que se oferecem como texto) e mostra o cursor de soltar
    /// (marca "gtk_drag_target"); quando somos nós que recebemos, ele não é
    /// avisado de que o arrasto acabou e o cursor ficaria lá.
    fn hide_drag_caret(&self) {
        if let Some(mark) = self.view.buffer().mark("gtk_drag_target") {
            mark.set_visible(false);
        }
    }

    fn place_cursor_at(&self, x: f64, y: f64) {
        let (bx, by) =
            self.view
                .window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        let buffer = self.view.buffer();
        let iter = self.view.iter_at_location(bx, by).unwrap_or(buffer.end_iter());
        buffer.place_cursor(&iter);
    }

    fn choose_files(this: &Rc<Self>) {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Imagens"));
        for ext in images::IMAGE_EXTENSIONS {
            filter.add_suffix(ext);
        }
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let dialog = gtk::FileDialog::builder()
            .title("Adicionar imagem")
            .accept_label("Adicionar")
            .modal(true)
            .filters(&filters)
            .default_filter(&filter)
            .build();
        let window = this.view.root().and_downcast::<gtk::Window>();
        this.emit_external_dialog(true);
        let weak = Rc::downgrade(this);
        glib::spawn_future_local(async move {
            let result = dialog.open_multiple_future(window.as_ref()).await;
            let Some(inner) = weak.upgrade() else { return };
            inner.emit_external_dialog(false);
            match result {
                Ok(model) => {
                    let files: Vec<gio::File> = (0..model.n_items())
                        .filter_map(|i| model.item(i).and_downcast::<gio::File>())
                        .collect();
                    inner.import_files(&files);
                }
                Err(e) if is_dismissed(&e) => {}
                Err(_) => {
                    inner.emit_error("Não foi possível abrir o seletor de arquivos".to_owned())
                }
            }
        });
    }

    fn open_image(this: &Rc<Self>, name: &str) {
        let Some(path) = images::image_path(&this.images_dir, name) else { return };
        let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(&path)));
        let window = this.view.root().and_downcast::<gtk::Window>();
        this.emit_external_dialog(true);
        let weak: Weak<Self> = Rc::downgrade(this);
        launcher.launch(window.as_ref(), gio::Cancellable::NONE, move |result| {
            if let Some(inner) = weak.upgrade()
                && let Err(e) = &result
                && !is_dismissed(e)
            {
                inner.emit_error("Não foi possível abrir a imagem".to_owned());
            }
            // O visualizador ainda está pegando o foco: espera um pouco.
            glib::timeout_add_local_once(VIEWER_GRACE, move || {
                if let Some(inner) = weak.upgrade() {
                    inner.emit_external_dialog(false);
                }
            });
        });
    }
}

fn is_dismissed(e: &glib::Error) -> bool {
    e.matches(gtk::DialogError::Dismissed)
        || e.matches(gtk::DialogError::Cancelled)
        || e.matches(gio::IOErrorEnum::Cancelled)
}

/// Uma vez por display: cantos arredondados das imagens.
fn install_css() {
    thread_local! {
        static INSTALLED: Cell<bool> = const { Cell::new(false) };
    }
    if INSTALLED.with(|i| i.replace(true)) {
        return;
    }
    if let Some(display) = gdk::Display::default() {
        let provider = gtk::CssProvider::new();
        provider.load_from_string(CSS);
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

// ----- WidthClamp --------------------------------------------------------------

/// Contêiner de um filho que não exige a largura mínima do filho: aloca
/// `max(largura, mínimo do filho)` e corta o excesso (só acontece por um
/// quadro, até as imagens serem reajustadas à largura nova). A altura é a
/// natural do filho (a área de texto cresce com o conteúdo; quem usa rola).
mod clamp {
    use gtk::prelude::*;
    use gtk::subclass::prelude::*;
    use gtk::glib;

    #[derive(Default)]
    pub(super) struct Imp;

    #[glib::object_subclass]
    impl ObjectSubclass for Imp {
        const NAME: &'static str = "NotesUbuntuDescWidthClamp";
        type Type = super::WidthClamp;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Imp {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Imp {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = self.obj().first_child() else {
                return (0, 0, -1, -1);
            };
            match orientation {
                gtk::Orientation::Horizontal => {
                    let (_, nat, _, _) = child.measure(orientation, for_size);
                    (0, nat, -1, -1)
                }
                _ => {
                    let (child_min_width, _, _, _) =
                        child.measure(gtk::Orientation::Horizontal, -1);
                    let width = if for_size < 0 { -1 } else { for_size.max(child_min_width) };
                    let (_, nat, _, _) = child.measure(orientation, width);
                    (nat, nat, -1, -1)
                }
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(child) = self.obj().first_child() {
                let (child_min_width, _, _, _) = child.measure(gtk::Orientation::Horizontal, -1);
                child.allocate(width.max(child_min_width), height, baseline, None);
            }
        }
    }
}

glib::wrapper! {
    struct WidthClamp(ObjectSubclass<clamp::Imp>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl WidthClamp {
    fn new(child: &impl IsA<gtk::Widget>) -> Self {
        let clamp: Self = glib::Object::builder()
            .property("overflow", gtk::Overflow::Hidden)
            .property("hexpand", true)
            .property("vexpand", true)
            .build();
        child.set_parent(&clamp);
        clamp
    }
}

// ----- lógica pura (testada) ----------------------------------------------------

/// Pedaço do buffer: texto como está ou uma imagem (âncora).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Run {
    Text(String),
    Image(String),
}

/// O que há de um lado de uma posição do buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Neighbor {
    /// Início ou fim do buffer.
    Edge,
    Newline,
    Text,
    Image,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Before,
    After,
}

/// Conteúdo do buffer para os segmentos de uma descrição: a própria descrição
/// com cada token trocado por uma imagem.
fn runs_from_segments(segments: &[Segment]) -> Vec<Run> {
    let mut runs = Vec::new();
    let mut text = String::new();
    for (i, segment) in segments.iter().enumerate() {
        if i > 0 {
            text.push('\n');
        }
        match segment {
            Segment::Text(t) => text.push_str(t),
            Segment::Image(name) => {
                if !text.is_empty() {
                    runs.push(Run::Text(std::mem::take(&mut text)));
                }
                runs.push(Run::Image(name.clone()));
            }
        }
    }
    if !text.is_empty() {
        runs.push(Run::Text(text));
    }
    runs
}

/// Serializa o buffer. Cada imagem vira um token na sua própria linha: se o
/// buffer tiver uma imagem colada a texto (ou a outra imagem), um `\n` é
/// acrescentado entre eles. Inverso exato de [`runs_from_segments`].
fn compose_runs(runs: &[Run]) -> String {
    let mut out = String::new();
    let mut after_image = false;
    for run in runs {
        match run {
            Run::Text(text) => {
                if text.is_empty() {
                    continue;
                }
                if after_image && !text.starts_with('\n') {
                    out.push('\n');
                }
                out.push_str(text);
                after_image = false;
            }
            Run::Image(name) => {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(&images::image_token(name));
                after_image = true;
            }
        }
    }
    out
}

/// Ao pôr uma imagem entre `prev` e `next`: precisa de `\n` antes / depois
/// para ela ficar na sua própria linha?
fn image_newlines(prev: Neighbor, next: Neighbor) -> (bool, bool) {
    let blocks = |n: Neighbor| matches!(n, Neighbor::Text | Neighbor::Image);
    (blocks(prev), blocks(next))
}

/// O usuário apagou só um `\n` e agora `prev` e `next` estão juntos. Se isso
/// colou uma imagem a algo, apaga a imagem do lado para onde o usuário apagou
/// (Backspace logo abaixo de uma imagem a remove; Delete no fim da linha
/// acima também). `None`: nada a remover (a imagem volta para a sua linha).
fn newline_delete_fix(prev: Neighbor, next: Neighbor, backspace: bool) -> Option<Side> {
    let content = |n: Neighbor| matches!(n, Neighbor::Text | Neighbor::Image);
    if backspace && prev == Neighbor::Image && content(next) {
        Some(Side::Before)
    } else if !backspace && next == Neighbor::Image && content(prev) {
        Some(Side::After)
    } else {
        None
    }
}

/// Tamanho para mostrar uma imagem `width`×`height` cabendo em
/// `max_width`×`max_height`: só reduz, mantém a proporção, mínimo 1 px.
fn fit_size(width: i32, height: i32, max_width: i32, max_height: i32) -> (i32, i32) {
    if width <= 0 || height <= 0 {
        return (1, 1);
    }
    let scale = (max_width.max(1) as f64 / width as f64)
        .min(max_height.max(1) as f64 / height as f64)
        .min(1.0);
    let w = ((width as f64 * scale).round() as i32).max(1);
    let h = ((height as f64 * scale).round() as i32).max(1);
    (w, h)
}

/// Mensagem (pt-BR) para uma falha ao importar uma imagem.
fn import_error_message(err: &io::Error, file: Option<&str>) -> String {
    let reason = match err.kind() {
        // Mensagens de `images` (já em português).
        io::ErrorKind::InvalidInput | io::ErrorKind::FileTooLarge => err.to_string(),
        io::ErrorKind::NotFound => "arquivo não encontrado".to_owned(),
        io::ErrorKind::PermissionDenied => "sem permissão de acesso".to_owned(),
        io::ErrorKind::StorageFull => "sem espaço em disco".to_owned(),
        _ => "erro ao ler ou gravar a imagem".to_owned(),
    };
    match file {
        Some(file) => format!("Não foi possível adicionar “{file}”: {reason}"),
        None => format!("Não foi possível adicionar a imagem: {reason}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Neighbor::{Edge, Image, Newline, Text};

    fn text(s: &str) -> Run {
        Run::Text(s.to_owned())
    }

    fn image(s: &str) -> Run {
        Run::Image(s.to_owned())
    }

    #[test]
    fn load_then_save_is_identity() {
        for s in [
            "",
            "só texto",
            "\n",
            "linha 1\nlinha 2\n",
            "antes\n![imagem](a.png)\ndepois",
            "![imagem](a.png)",
            "![imagem](a.png)\n![imagem](b.jpg)",
            "![imagem](a.png)\n\n![imagem](b.jpg)\n",
            "\n![imagem](a.png)\nfim",
            "x\n ![imagem](a.png)\ny",
            "x\n![imagem](../a.png)\ny",
            "veja ![imagem](a.png) aqui",
            "objeto \u{FFFC} literal",
            "\n\n![imagem](a.png)\n\n",
        ] {
            let runs = runs_from_segments(&images::parse_description(s));
            assert_eq!(compose_runs(&runs), s, "{s:?}");
        }
    }

    #[test]
    fn buffer_runs_for_description() {
        let runs = runs_from_segments(&images::parse_description(
            "a\n![imagem](x.png)\n![imagem](y.gif)\nb",
        ));
        assert_eq!(runs, [text("a\n"), image("x.png"), text("\n"), image("y.gif"), text("\nb")]);
        assert_eq!(
            runs_from_segments(&images::parse_description("![imagem](x.png)")),
            [image("x.png")]
        );
        // Texto que só parece token continua texto.
        assert_eq!(
            runs_from_segments(&images::parse_description("![imagem](a.exe)")),
            [text("![imagem](a.exe)")]
        );
    }

    #[test]
    fn compose_puts_each_image_on_its_own_line() {
        assert_eq!(compose_runs(&[text("abc"), image("a.png")]), "abc\n![imagem](a.png)");
        assert_eq!(compose_runs(&[image("a.png"), text("abc")]), "![imagem](a.png)\nabc");
        assert_eq!(
            compose_runs(&[image("a.png"), image("b.png")]),
            "![imagem](a.png)\n![imagem](b.png)"
        );
        assert_eq!(
            compose_runs(&[text("ab"), image("a.png"), text("cd")]),
            "ab\n![imagem](a.png)\ncd"
        );
        // Já separados: nada a acrescentar.
        assert_eq!(
            compose_runs(&[text("ab\n"), image("a.png"), text("\ncd")]),
            "ab\n![imagem](a.png)\ncd"
        );
        assert_eq!(compose_runs(&[]), "");
        assert_eq!(compose_runs(&[text(""), image("a.png"), text("")]), "![imagem](a.png)");
        // Resultado sempre volta como as mesmas imagens.
        let s = compose_runs(&[text("x"), image("a.png"), image("b.png"), text("y")]);
        assert_eq!(
            images::parse_description(&s),
            [
                Segment::Text("x".into()),
                Segment::Image("a.png".into()),
                Segment::Image("b.png".into()),
                Segment::Text("y".into())
            ]
        );
    }

    #[test]
    fn newlines_around_inserted_image() {
        // Buffer vazio / linha vazia: nada.
        assert_eq!(image_newlines(Edge, Edge), (false, false));
        assert_eq!(image_newlines(Newline, Newline), (false, false));
        assert_eq!(image_newlines(Newline, Edge), (false, false));
        // Fim de uma linha de texto: quebra antes.
        assert_eq!(image_newlines(Text, Edge), (true, false));
        assert_eq!(image_newlines(Text, Newline), (true, false));
        // Início de uma linha de texto: quebra depois.
        assert_eq!(image_newlines(Edge, Text), (false, true));
        assert_eq!(image_newlines(Newline, Text), (false, true));
        // Meio da linha: divide.
        assert_eq!(image_newlines(Text, Text), (true, true));
        // Junto de outra imagem.
        assert_eq!(image_newlines(Image, Edge), (true, false));
        assert_eq!(image_newlines(Newline, Image), (false, true));
    }

    #[test]
    fn deleting_the_newline_of_an_image() {
        // Backspace no início da linha abaixo da imagem: remove a imagem.
        assert_eq!(newline_delete_fix(Image, Text, true), Some(Side::Before));
        assert_eq!(newline_delete_fix(Image, Image, true), Some(Side::Before));
        // Delete no fim da linha acima da imagem: remove a imagem.
        assert_eq!(newline_delete_fix(Text, Image, false), Some(Side::After));
        assert_eq!(newline_delete_fix(Image, Image, false), Some(Side::After));
        // Para o outro lado não remove (a quebra é reposta).
        assert_eq!(newline_delete_fix(Text, Image, true), None);
        assert_eq!(newline_delete_fix(Image, Text, false), None);
        // Nada colado: nada a fazer.
        assert_eq!(newline_delete_fix(Image, Newline, true), None);
        assert_eq!(newline_delete_fix(Image, Edge, true), None);
        assert_eq!(newline_delete_fix(Text, Text, true), None);
        assert_eq!(newline_delete_fix(Edge, Image, false), None);
    }

    #[test]
    fn fit_only_shrinks_and_keeps_aspect() {
        assert_eq!(fit_size(100, 50, 400, 360), (100, 50));
        assert_eq!(fit_size(800, 400, 400, 360), (400, 200));
        assert_eq!(fit_size(400, 1200, 400, 360), (120, 360));
        assert_eq!(fit_size(1000, 1000, 300, 360), (300, 300));
        assert_eq!(fit_size(10000, 1, 100, 360), (100, 1));
        assert_eq!(fit_size(0, 10, 100, 100), (1, 1));
        assert_eq!(fit_size(50, 50, 0, 0), (1, 1));
    }

    #[test]
    fn import_errors_in_portuguese() {
        let e = io::Error::new(io::ErrorKind::FileTooLarge, "imagem grande demais (máximo 25 MB)");
        assert_eq!(
            import_error_message(&e, Some("foto.png")),
            "Não foi possível adicionar “foto.png”: imagem grande demais (máximo 25 MB)"
        );
        let e = io::Error::from(io::ErrorKind::NotFound);
        assert_eq!(
            import_error_message(&e, None),
            "Não foi possível adicionar a imagem: arquivo não encontrado"
        );
        let e = io::Error::from(io::ErrorKind::PermissionDenied);
        assert!(import_error_message(&e, None).ends_with("sem permissão de acesso"));
        let e = io::Error::other("boom");
        assert!(import_error_message(&e, None).ends_with("erro ao ler ou gravar a imagem"));
    }
}

//! Modelo de dados das atividades (sem dependência de GTK).
//!
//! `TaskList` guarda duas listas:
//! - `pending`: atividades pendentes, na ordem escolhida pelo usuário;
//! - `done`: atividades concluídas, da mais recente para a mais antiga.
//!
//! Invariantes (garantidas pela API e restauradas por [`TaskList::normalize`]):
//! - IDs são únicos entre as duas listas e sempre menores que `next_id`;
//! - `completed_at` é `Some(..)` se e somente se a atividade está em `done`;
//! - `due`, se presente, é uma data válida `AAAA-MM-DD`;
//! - toda categoria usada por uma atividade está em `categories` (com a mesma
//!   grafia), e `categories` não tem repetidas (ignorando maiúsculas) e está
//!   ordenada.
#![allow(dead_code)] // parte da API ainda não é usada pelo main.rs

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer, Serialize};

pub type TaskId = u64;

/// Versão atual do formato JSON.
///
/// - 1: `id`, `text`, `created_at`, `completed_at`;
/// - 2: + `priority`, `due`, `category`, `description` nas atividades e
///   `categories` na lista (arquivos da versão 1 carregam com os padrões).
pub const FORMAT_VERSION: u32 = 2;

/// Prioridade de uma atividade. JSON: `"baixa"`, `"media"`, `"alta"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    #[default]
    Baixa,
    Media,
    Alta,
}

impl Priority {
    /// Da menor para a maior.
    pub const ALL: [Priority; 3] = [Priority::Baixa, Priority::Media, Priority::Alta];

    /// Nome para exibir ("Baixa", "Média", "Alta").
    pub fn label(self) -> &'static str {
        match self {
            Priority::Baixa => "Baixa",
            Priority::Media => "Média",
            Priority::Alta => "Alta",
        }
    }
}

/// Aceita qualquer valor: o que não for uma prioridade conhecida vira o padrão,
/// para um arquivo editado à mão não invalidar a lista inteira.
fn lenient_priority<'de, D: Deserializer<'de>>(d: D) -> Result<Priority, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(match value.as_str() {
        Some("media") => Priority::Media,
        Some("alta") => Priority::Alta,
        _ => Priority::Baixa,
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: TaskId,
    pub text: String,
    /// Segundos Unix.
    pub created_at: i64,
    /// `Some(..)` se e somente se a atividade está em `done`.
    #[serde(default)]
    pub completed_at: Option<i64>,
    #[serde(default, deserialize_with = "lenient_priority")]
    pub priority: Priority,
    /// Data de entrega `AAAA-MM-DD` (sempre válida; veja [`parse_date`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<String>,
    /// Sempre presente em [`TaskList::categories`], com a mesma grafia.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// Texto livre; cada imagem ocupa uma linha própria (veja `crate::images`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// Devolvido por [`TaskList::remove`], para a UI oferecer "Desfazer".
#[derive(Clone, Debug)]
pub struct Removed {
    pub task: Task,
    pub was_done: bool,
    pub index: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaskList {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    next_id: TaskId,
    #[serde(default)]
    pending: Vec<Task>,
    #[serde(default)]
    done: Vec<Task>,
    /// Categorias conhecidas (para reuso), ordenadas; veja [`TaskList::categories`].
    #[serde(default)]
    categories: Vec<String>,
}

fn default_version() -> u32 {
    FORMAT_VERSION
}

impl Default for TaskList {
    fn default() -> Self {
        Self {
            version: FORMAT_VERSION,
            next_id: 1,
            pending: Vec::new(),
            done: Vec::new(),
            categories: Vec::new(),
        }
    }
}

/// Instante atual em segundos Unix.
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl TaskList {
    pub fn pending(&self) -> &[Task] {
        &self.pending
    }

    /// Concluídas, da mais recente para a mais antiga.
    pub fn done(&self) -> &[Task] {
        &self.done
    }

    pub fn get(&self, id: TaskId) -> Option<&Task> {
        self.pending
            .iter()
            .chain(self.done.iter())
            .find(|t| t.id == id)
    }

    /// `true` se não há nenhuma atividade (pendente ou concluída).
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty() && self.done.is_empty()
    }

    /// Adiciona ao FIM das pendentes. Remove espaços nas pontas; `None` se o texto ficar vazio.
    pub fn add(&mut self, text: &str) -> Option<TaskId> {
        self.add_at(text, now())
    }

    fn add_at(&mut self, text: &str, now: i64) -> Option<TaskId> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        let id = self.alloc_id();
        self.pending.push(Task {
            id,
            text: text.to_owned(),
            created_at: now,
            completed_at: None,
            priority: Priority::default(),
            due: None,
            category: None,
            description: String::new(),
        });
        Some(id)
    }

    /// `true`: sai das pendentes e entra no INÍCIO das concluídas (com `completed_at`).
    /// `false`: sai das concluídas e entra no FIM das pendentes.
    /// Devolve `false` (sem alterar nada) se o id não está na lista de origem.
    pub fn set_done(&mut self, id: TaskId, done: bool) -> bool {
        self.set_done_at(id, done, now())
    }

    fn set_done_at(&mut self, id: TaskId, done: bool, now: i64) -> bool {
        if done {
            let Some(pos) = position(&self.pending, id) else {
                return false;
            };
            let mut task = self.pending.remove(pos);
            task.completed_at = Some(now);
            self.done.insert(0, task);
        } else {
            let Some(pos) = position(&self.done, id) else {
                return false;
            };
            let mut task = self.done.remove(pos);
            task.completed_at = None;
            self.pending.push(task);
        }
        true
    }

    /// Altera o texto (pendente ou concluída). Texto vazio após `trim` é rejeitado.
    pub fn edit(&mut self, id: TaskId, text: &str) -> bool {
        let text = text.trim();
        if text.is_empty() {
            return false;
        }
        match self.task_mut(id) {
            Some(task) => {
                if task.text != text {
                    task.text = text.to_owned();
                }
                true
            }
            None => false,
        }
    }

    pub fn remove(&mut self, id: TaskId) -> Option<Removed> {
        if let Some(index) = position(&self.pending, id) {
            let task = self.pending.remove(index);
            return Some(Removed {
                task,
                was_done: false,
                index,
            });
        }
        if let Some(index) = position(&self.done, id) {
            let task = self.done.remove(index);
            return Some(Removed {
                task,
                was_done: true,
                index,
            });
        }
        None
    }

    /// Desfaz um [`remove`](Self::remove): reinsere no índice original (limitado ao
    /// tamanho atual) da lista certa. Ignorado se o id já existe na lista.
    pub fn restore(&mut self, removed: Removed) {
        let Removed {
            mut task,
            was_done,
            index,
        } = removed;
        if self.get(task.id).is_some() {
            return;
        }
        self.bump_next_id(task.id);
        register_task_category(&mut self.categories, &mut task);
        let list = if was_done {
            task.completed_at.get_or_insert(task.created_at);
            &mut self.done
        } else {
            task.completed_at = None;
            &mut self.pending
        };
        let index = index.min(list.len());
        list.insert(index, task);
    }

    /// Reordena dentro das pendentes; `to_index` é o índice final (limitado).
    pub fn move_pending(&mut self, id: TaskId, to_index: usize) -> bool {
        let Some(from) = position(&self.pending, id) else {
            return false;
        };
        let task = self.pending.remove(from);
        let to = to_index.min(self.pending.len());
        self.pending.insert(to, task);
        true
    }

    /// Remove todas as concluídas e as devolve (na ordem de `done`), para "Desfazer".
    pub fn clear_done(&mut self) -> Vec<Task> {
        std::mem::take(&mut self.done)
    }

    /// Desfaz [`clear_done`](Self::clear_done): as atividades voltam na mesma ordem,
    /// depois (abaixo) de qualquer atividade concluída desde então — que é mais
    /// recente. IDs que já existem na lista são ignorados.
    pub fn restore_done(&mut self, tasks: Vec<Task>) {
        for mut task in tasks {
            if self.get(task.id).is_some() {
                continue;
            }
            self.bump_next_id(task.id);
            register_task_category(&mut self.categories, &mut task);
            task.completed_at.get_or_insert(task.created_at);
            self.done.push(task);
        }
    }

    /// Restaura as invariantes depois de carregar de disco: versão atual,
    /// `next_id` acima de todos os ids, ids duplicados renumerados,
    /// `completed_at` coerente com a lista onde a atividade está, `due`
    /// inválido descartado e categorias normalizadas/registradas/sem repetição.
    pub fn normalize(&mut self) {
        self.version = FORMAT_VERSION;
        let max_id = self
            .pending
            .iter()
            .chain(self.done.iter())
            .map(|t| t.id)
            .max()
            .unwrap_or(0);
        self.next_id = self.next_id.max(max_id.saturating_add(1)).max(1);

        let mut seen = HashSet::new();
        let mut next_id = self.next_id;
        for task in self.pending.iter_mut().chain(self.done.iter_mut()) {
            if !seen.insert(task.id) {
                task.id = next_id;
                next_id += 1;
                seen.insert(task.id);
            }
        }
        self.next_id = next_id;

        for task in &mut self.pending {
            task.completed_at = None;
        }
        for task in &mut self.done {
            task.completed_at.get_or_insert(task.created_at);
        }

        let known = std::mem::take(&mut self.categories);
        for name in known {
            if let Some(name) = normalize_category(&name) {
                register_category(&mut self.categories, name);
            }
        }
        for task in self.pending.iter_mut().chain(self.done.iter_mut()) {
            if task.due.as_deref().is_some_and(|d| parse_date(d).is_none()) {
                task.due = None;
            }
            task.category = task.category.as_deref().and_then(normalize_category);
            register_task_category(&mut self.categories, task);
        }
    }

    // ----- detalhes da atividade ------------------------------------------------

    /// Altera a prioridade (pendente ou concluída). `false` se o id não existe.
    pub fn set_priority(&mut self, id: TaskId, priority: Priority) -> bool {
        match self.task_mut(id) {
            Some(task) => {
                task.priority = priority;
                true
            }
            None => false,
        }
    }

    /// Define (`Some("AAAA-MM-DD")`) ou remove (`None`) a data de entrega.
    /// Data inválida (formato estrito, sem espaços; veja [`parse_date`]) ou id
    /// inexistente: `false`, sem alterar nada.
    pub fn set_due(&mut self, id: TaskId, due: Option<&str>) -> bool {
        if due.is_some_and(|d| parse_date(d).is_none()) {
            return false;
        }
        match self.task_mut(id) {
            Some(task) => {
                task.due = due.map(str::to_owned);
                true
            }
            None => false,
        }
    }

    /// Define ou remove a categoria. O nome é normalizado (pontas aparadas,
    /// espaços internos reduzidos a um); vazio equivale a `None`. Um nome novo
    /// entra em [`categories`](Self::categories); um que já existe (ignorando
    /// maiúsculas) reaproveita a grafia existente. `false` se o id não existe.
    pub fn set_category(&mut self, id: TaskId, category: Option<&str>) -> bool {
        if self.get(id).is_none() {
            return false;
        }
        let category = category
            .and_then(normalize_category)
            .map(|name| register_category(&mut self.categories, name));
        if let Some(task) = self.task_mut(id) {
            task.category = category;
        }
        true
    }

    /// Categorias conhecidas, em ordem alfabética (sem diferenciar maiúsculas
    /// nem acentos comuns).
    pub fn categories(&self) -> &[String] {
        &self.categories
    }

    /// Registra uma categoria sem atribuí-la a nenhuma atividade. Devolve a
    /// grafia guardada (a existente, se já havia), ou `None` se o nome é vazio.
    pub fn add_category(&mut self, name: &str) -> Option<String> {
        normalize_category(name).map(|name| register_category(&mut self.categories, name))
    }

    /// Remove a categoria (ignorando maiúsculas) da lista e das atividades que a
    /// usam. Devolve quantas atividades foram alteradas.
    pub fn remove_category(&mut self, name: &str) -> usize {
        let Some(key) = normalize_category(name).map(|n| n.to_lowercase()) else {
            return 0;
        };
        self.categories.retain(|c| c.to_lowercase() != key);
        let mut affected = 0;
        for task in self.pending.iter_mut().chain(self.done.iter_mut()) {
            if task.category.as_ref().is_some_and(|c| c.to_lowercase() == key) {
                task.category = None;
                affected += 1;
            }
        }
        affected
    }

    /// Altera a descrição, guardada como veio exceto pelos espaços/quebras de
    /// linha no final. `false` se o id não existe.
    pub fn set_description(&mut self, id: TaskId, description: &str) -> bool {
        let description = description.trim_end();
        match self.task_mut(id) {
            Some(task) => {
                if task.description != description {
                    task.description = description.to_owned();
                }
                true
            }
            None => false,
        }
    }

    fn task_mut(&mut self, id: TaskId) -> Option<&mut Task> {
        self.pending
            .iter_mut()
            .chain(self.done.iter_mut())
            .find(|t| t.id == id)
    }

    fn alloc_id(&mut self) -> TaskId {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        id
    }

    fn bump_next_id(&mut self, id: TaskId) {
        if self.next_id <= id {
            self.next_id = id + 1;
        }
    }
}

fn position(list: &[Task], id: TaskId) -> Option<usize> {
    list.iter().position(|t| t.id == id)
}

// ----- categorias ---------------------------------------------------------------

/// Apara as pontas e reduz espaços internos a um só; `None` se ficar vazio.
fn normalize_category(name: &str) -> Option<String> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    (!name.is_empty()).then_some(name)
}

/// Garante `name` (já normalizado) em `categories`, mantendo a ordem, e devolve
/// a grafia guardada (a existente, se já havia uma igual ignorando maiúsculas).
fn register_category(categories: &mut Vec<String>, name: String) -> String {
    let key = name.to_lowercase();
    if let Some(existing) = categories.iter().find(|c| c.to_lowercase() == key) {
        return existing.clone();
    }
    categories.push(name.clone());
    categories.sort_by(|a, b| {
        category_sort_key(a)
            .cmp(&category_sort_key(b))
            .then_with(|| a.cmp(b))
    });
    name
}

/// Registra a categoria da atividade (já normalizada) e ajusta sua grafia.
fn register_task_category(categories: &mut Vec<String>, task: &mut Task) {
    if let Some(name) = task.category.take() {
        task.category = Some(register_category(categories, name));
    }
}

/// Chave de ordenação: minúsculas, sem os acentos usuais do português.
fn category_sort_key(name: &str) -> String {
    name.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            c => c,
        })
        .collect()
}

// ----- datas ----------------------------------------------------------------------

/// Interpreta estritamente `AAAA-MM-DD` (4+2+2 dígitos, ano >= 1) como uma data
/// real do calendário gregoriano. Devolve `(ano, mês, dia)`.
pub fn parse_date(s: &str) -> Option<(i32, u32, u32)> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let num = |digits: &[u8]| {
        digits.iter().try_fold(0u32, |acc, &c| {
            c.is_ascii_digit().then(|| acc * 10 + u32::from(c - b'0'))
        })
    };
    let (year, month, day) = (num(&b[0..4])?, num(&b[5..7])?, num(&b[8..10])?);
    if year == 0 || !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
        return None;
    }
    Some((year as i32, month, day))
}

/// `AAAA-MM-DD` -> `dd/mm/aaaa`; `None` se a data é inválida.
pub fn format_date_br(s: &str) -> Option<String> {
    let (year, month, day) = parse_date(s)?;
    Some(format!("{day:02}/{month:02}/{year:04}"))
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(tasks: &[Task]) -> Vec<&str> {
        tasks.iter().map(|t| t.text.as_str()).collect()
    }

    fn list_with(names: &[&str]) -> (TaskList, Vec<TaskId>) {
        let mut list = TaskList::default();
        let ids = names
            .iter()
            .map(|n| list.add_at(n, 100).unwrap())
            .collect();
        (list, ids)
    }

    #[test]
    fn add_trims_and_appends() {
        let mut list = TaskList::default();
        let a = list.add_at("  primeira \n", 10).unwrap();
        let b = list.add_at("segunda", 11).unwrap();
        assert_ne!(a, b);
        assert_eq!(texts(list.pending()), ["primeira", "segunda"]);
        let t = list.get(a).unwrap();
        assert_eq!(t.created_at, 10);
        assert_eq!(t.completed_at, None);
        assert!(list.done().is_empty());
    }

    #[test]
    fn add_rejects_empty() {
        let mut list = TaskList::default();
        assert_eq!(list.add(""), None);
        assert_eq!(list.add("   \t\n"), None);
        assert!(list.is_empty());
        assert!(list.add("ok").is_some());
    }

    #[test]
    fn set_done_moves_to_front_of_done() {
        let (mut list, ids) = list_with(&["a", "b", "c"]);
        assert!(list.set_done_at(ids[1], true, 200));
        assert!(list.set_done_at(ids[0], true, 300));
        assert_eq!(texts(list.pending()), ["c"]);
        assert_eq!(texts(list.done()), ["a", "b"]);
        assert_eq!(list.get(ids[0]).unwrap().completed_at, Some(300));
        assert_eq!(list.get(ids[1]).unwrap().completed_at, Some(200));
        // Já concluída: no-op.
        assert!(!list.set_done_at(ids[0], true, 400));
        assert_eq!(list.get(ids[0]).unwrap().completed_at, Some(300));
        assert_eq!(texts(list.done()), ["a", "b"]);
    }

    #[test]
    fn set_undone_moves_to_end_of_pending() {
        let (mut list, ids) = list_with(&["a", "b", "c"]);
        assert!(list.set_done_at(ids[0], true, 200));
        assert!(list.set_done(ids[0], false));
        assert_eq!(texts(list.pending()), ["b", "c", "a"]);
        assert!(list.done().is_empty());
        assert_eq!(list.get(ids[0]).unwrap().completed_at, None);
        // Já pendente / inexistente: no-op.
        assert!(!list.set_done(ids[1], false));
        assert!(!list.set_done(999, true));
        assert!(!list.set_done(999, false));
        assert_eq!(texts(list.pending()), ["b", "c", "a"]);
    }

    #[test]
    fn set_done_uses_real_clock() {
        let mut list = TaskList::default();
        let id = list.add("x").unwrap();
        let before = now();
        assert!(list.set_done(id, true));
        assert!(list.get(id).unwrap().completed_at.unwrap() >= before);
    }

    #[test]
    fn edit_pending_and_done() {
        let (mut list, ids) = list_with(&["a", "b"]);
        list.set_done_at(ids[1], true, 200);
        assert!(list.edit(ids[0], "  A editada "));
        assert!(list.edit(ids[1], "B"));
        assert_eq!(list.get(ids[0]).unwrap().text, "A editada");
        assert_eq!(list.get(ids[1]).unwrap().text, "B");
        assert!(!list.edit(ids[0], "   "));
        assert_eq!(list.get(ids[0]).unwrap().text, "A editada");
        assert!(!list.edit(999, "x"));
    }

    #[test]
    fn remove_and_restore_pending_at_various_indexes() {
        for i in 0..4 {
            let (mut list, ids) = list_with(&["a", "b", "c", "d"]);
            let before = list.clone();
            let removed = list.remove(ids[i]).unwrap();
            assert!(!removed.was_done);
            assert_eq!(removed.index, i);
            assert_eq!(list.pending().len(), 3);
            assert!(list.get(ids[i]).is_none());
            list.restore(removed);
            assert_eq!(list, before);
        }
    }

    #[test]
    fn remove_and_restore_done_at_various_indexes() {
        for i in 0..3 {
            let (mut list, ids) = list_with(&["a", "b", "c", "p"]);
            for (t, id) in ids[..3].iter().enumerate() {
                list.set_done_at(*id, true, 200 + t as i64);
            }
            assert_eq!(texts(list.done()), ["c", "b", "a"]);
            let before = list.clone();
            let id = list.done()[i].id;
            let removed = list.remove(id).unwrap();
            assert!(removed.was_done);
            assert_eq!(removed.index, i);
            list.restore(removed);
            assert_eq!(list, before);
        }
    }

    #[test]
    fn restore_clamps_index_and_ignores_duplicates() {
        let (mut list, ids) = list_with(&["a", "b", "c"]);
        let removed = list.remove(ids[2]).unwrap();
        list.remove(ids[1]).unwrap();
        list.restore(removed.clone());
        assert_eq!(texts(list.pending()), ["a", "c"]);
        // Restaurar de novo não duplica.
        list.restore(removed);
        assert_eq!(texts(list.pending()), ["a", "c"]);
        assert!(list.remove(999).is_none());
    }

    #[test]
    fn move_pending_forward_backward_clamped() {
        let (mut list, ids) = list_with(&["a", "b", "c", "d"]);
        assert!(list.move_pending(ids[0], 2));
        assert_eq!(texts(list.pending()), ["b", "c", "a", "d"]);
        assert!(list.move_pending(ids[3], 0));
        assert_eq!(texts(list.pending()), ["d", "b", "c", "a"]);
        assert!(list.move_pending(ids[3], 100));
        assert_eq!(texts(list.pending()), ["b", "c", "a", "d"]);
        assert!(list.move_pending(ids[2], 1));
        assert_eq!(texts(list.pending()), ["b", "c", "a", "d"]);
        assert!(!list.move_pending(999, 0));
        list.set_done_at(ids[1], true, 200);
        assert!(!list.move_pending(ids[1], 0));
    }

    #[test]
    fn clear_done_and_restore_done_ordering() {
        let (mut list, ids) = list_with(&["a", "b", "c", "d"]);
        list.set_done_at(ids[0], true, 200);
        list.set_done_at(ids[1], true, 300);
        assert_eq!(texts(list.done()), ["b", "a"]);

        let cleared = list.clear_done();
        assert_eq!(texts(&cleared), ["b", "a"]);
        assert!(list.done().is_empty());

        // Nova conclusão depois da limpeza fica no topo.
        list.set_done_at(ids[2], true, 400);
        list.restore_done(cleared.clone());
        assert_eq!(texts(list.done()), ["c", "b", "a"]);
        assert_eq!(list.get(ids[0]).unwrap().completed_at, Some(200));

        // Restaurar de novo não duplica.
        list.restore_done(cleared);
        assert_eq!(texts(list.done()), ["c", "b", "a"]);
    }

    #[test]
    fn json_shape() {
        let (mut list, ids) = list_with(&["a", "b"]);
        list.set_done_at(ids[1], true, 200);
        let v: serde_json::Value = serde_json::to_value(&list).unwrap();
        assert_eq!(v["version"], 2);
        assert_eq!(v["next_id"], 3);
        assert_eq!(v["pending"][0]["text"], "a");
        assert_eq!(v["pending"][0]["completed_at"], serde_json::Value::Null);
        assert_eq!(v["done"][0]["completed_at"], 200);
        let s = serde_json::to_string(&list).unwrap();
        let pos = |k: &str| s.find(k).unwrap();
        assert!(pos("\"version\"") < pos("\"next_id\""));
        assert!(pos("\"next_id\"") < pos("\"pending\""));
        assert!(pos("\"pending\"") < pos("\"done\""));
    }

    #[test]
    fn next_id_unique_after_roundtrip_with_bad_next_id() {
        let (mut list, ids) = list_with(&["a", "b", "c"]);
        list.set_done_at(ids[2], true, 200);
        let mut v = serde_json::to_value(&list).unwrap();
        v["next_id"] = 1.into();
        let mut loaded: TaskList = serde_json::from_value(v).unwrap();
        loaded.normalize();
        let new = loaded.add("d").unwrap();
        assert!(!ids.contains(&new));
        assert!(new > *ids.iter().max().unwrap());
    }

    #[test]
    fn accepts_missing_version_and_next_id() {
        let json = r#"{
            "pending": [{"id": 5, "text": "a", "created_at": 1}],
            "done": [{"id": 9, "text": "b", "created_at": 2, "completed_at": 3}]
        }"#;
        let mut list: TaskList = serde_json::from_str(json).unwrap();
        list.normalize();
        assert_eq!(list.version, FORMAT_VERSION);
        assert_eq!(list.add("c"), Some(10));
        let empty: TaskList = serde_json::from_str("{}").unwrap();
        assert!(empty.is_empty());
    }

    #[test]
    fn normalize_fixes_duplicates_and_completed_at() {
        let json = r#"{"version":1,"next_id":0,
            "pending": [{"id": 1, "text": "a", "created_at": 1, "completed_at": 50},
                        {"id": 1, "text": "b", "created_at": 2}],
            "done": [{"id": 2, "text": "c", "created_at": 7, "completed_at": null}]}"#;
        let mut list: TaskList = serde_json::from_str(json).unwrap();
        list.normalize();
        let mut all: Vec<TaskId> = list
            .pending()
            .iter()
            .chain(list.done())
            .map(|t| t.id)
            .collect();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), 3);
        assert_eq!(list.pending()[0].completed_at, None);
        assert_eq!(list.done()[0].completed_at, Some(7));
        let new = list.add("d").unwrap();
        assert!(!all.contains(&new));
    }

    // ----- versão 2: detalhes ------------------------------------------------------

    #[test]
    fn new_task_has_default_details() {
        let (list, ids) = list_with(&["a"]);
        let t = list.get(ids[0]).unwrap();
        assert_eq!(t.priority, Priority::Baixa);
        assert_eq!(t.due, None);
        assert_eq!(t.category, None);
        assert_eq!(t.description, "");
        assert!(list.categories().is_empty());
    }

    #[test]
    fn priority_helpers_and_json() {
        assert_eq!(Priority::default(), Priority::Baixa);
        assert_eq!(Priority::ALL, [Priority::Baixa, Priority::Media, Priority::Alta]);
        assert_eq!(Priority::Media.label(), "Média");
        assert_eq!(serde_json::to_value(Priority::Media).unwrap(), "media");
        assert_eq!(serde_json::to_value(Priority::Alta).unwrap(), "alta");
        assert_eq!(serde_json::to_value(Priority::Baixa).unwrap(), "baixa");
    }

    #[test]
    fn set_priority_pending_and_done() {
        let (mut list, ids) = list_with(&["a", "b"]);
        list.set_done_at(ids[1], true, 200);
        assert!(list.set_priority(ids[0], Priority::Alta));
        assert!(list.set_priority(ids[1], Priority::Media));
        assert_eq!(list.get(ids[0]).unwrap().priority, Priority::Alta);
        assert_eq!(list.get(ids[1]).unwrap().priority, Priority::Media);
        assert!(!list.set_priority(999, Priority::Alta));
    }

    #[test]
    fn parse_date_validation() {
        assert_eq!(parse_date("2024-02-29"), Some((2024, 2, 29)));
        assert_eq!(parse_date("2000-02-29"), Some((2000, 2, 29)));
        assert_eq!(parse_date("2026-12-31"), Some((2026, 12, 31)));
        assert_eq!(parse_date("0001-01-01"), Some((1, 1, 1)));
        for bad in [
            "2023-02-29",
            "1900-02-29",
            "2026-13-01",
            "2026-00-10",
            "2026-04-31",
            "2026-01-00",
            "2026-01-32",
            "0000-01-01",
            "2026-1-5",
            "2026-01-5",
            "26-01-05",
            " 2026-01-05",
            "2026-01-05 ",
            "2026/01/05",
            "2026-01-05T00",
            "+026-01-05",
            "2026-0a-05",
            "２０２６-01-05",
            "",
        ] {
            assert_eq!(parse_date(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn format_date_br_works() {
        assert_eq!(format_date_br("2026-03-07").as_deref(), Some("07/03/2026"));
        assert_eq!(format_date_br("2024-02-29").as_deref(), Some("29/02/2024"));
        assert_eq!(format_date_br("2023-02-29"), None);
        assert_eq!(format_date_br("lixo"), None);
    }

    #[test]
    fn set_due_validates() {
        let (mut list, ids) = list_with(&["a"]);
        let id = ids[0];
        assert!(list.set_due(id, Some("2024-02-29")));
        assert_eq!(list.get(id).unwrap().due.as_deref(), Some("2024-02-29"));
        for bad in ["2023-02-29", "2026-13-01", "2026-1-5", ""] {
            assert!(!list.set_due(id, Some(bad)), "{bad:?}");
            assert_eq!(list.get(id).unwrap().due.as_deref(), Some("2024-02-29"));
        }
        assert!(list.set_due(id, None));
        assert_eq!(list.get(id).unwrap().due, None);
        assert!(!list.set_due(999, Some("2026-01-01")));
        assert!(!list.set_due(999, None));
    }

    #[test]
    fn set_category_normalizes_and_registers() {
        let (mut list, ids) = list_with(&["a", "b", "c"]);
        assert!(list.set_category(ids[0], Some("  Casa   e\tjardim ")));
        assert_eq!(list.get(ids[0]).unwrap().category.as_deref(), Some("Casa e jardim"));
        assert_eq!(list.categories(), ["Casa e jardim"]);

        // Mesmo nome com outra capitalização reaproveita a grafia existente.
        assert!(list.set_category(ids[1], Some("CASA E JARDIM")));
        assert_eq!(list.get(ids[1]).unwrap().category.as_deref(), Some("Casa e jardim"));
        assert_eq!(list.categories(), ["Casa e jardim"]);

        // Vazio equivale a None.
        assert!(list.set_category(ids[1], Some("   ")));
        assert_eq!(list.get(ids[1]).unwrap().category, None);
        assert!(list.set_category(ids[0], None));
        assert_eq!(list.get(ids[0]).unwrap().category, None);
        // A categoria continua disponível para reuso.
        assert_eq!(list.categories(), ["Casa e jardim"]);

        assert!(!list.set_category(999, Some("Nova")));
        assert_eq!(list.categories(), ["Casa e jardim"]);
    }

    #[test]
    fn categories_sorted_case_and_accent_insensitive() {
        let (mut list, ids) = list_with(&["a"]);
        for name in ["trabalho", "Escola", "Ética", "alfa", "Zeta", "ônibus"] {
            assert!(list.set_category(ids[0], Some(name)));
        }
        assert_eq!(
            list.categories(),
            ["alfa", "Escola", "Ética", "ônibus", "trabalho", "Zeta"]
        );
        assert_eq!(list.add_category(" ESCOLA ").as_deref(), Some("Escola"));
        assert_eq!(list.add_category("Beta").as_deref(), Some("Beta"));
        assert_eq!(list.add_category("  "), None);
        assert_eq!(list.categories().len(), 7);
        assert_eq!(list.categories()[1], "Beta");
    }

    #[test]
    fn category_survives_task_deletion_and_remove_category() {
        let (mut list, ids) = list_with(&["a", "b", "c"]);
        list.set_category(ids[0], Some("Casa"));
        list.set_category(ids[1], Some("casa"));
        list.set_category(ids[2], Some("Trabalho"));
        list.set_done_at(ids[1], true, 200);

        list.remove(ids[2]).unwrap();
        assert_eq!(list.categories(), ["Casa", "Trabalho"]);

        assert_eq!(list.remove_category("  CASA "), 2);
        assert_eq!(list.categories(), ["Trabalho"]);
        assert_eq!(list.get(ids[0]).unwrap().category, None);
        assert_eq!(list.get(ids[1]).unwrap().category, None);
        assert_eq!(list.remove_category("Trabalho"), 0);
        assert!(list.categories().is_empty());
        assert_eq!(list.remove_category("inexistente"), 0);
        assert_eq!(list.remove_category(""), 0);
    }

    #[test]
    fn restore_reregisters_category() {
        let (mut list, ids) = list_with(&["a", "b"]);
        list.set_category(ids[0], Some("Casa"));
        list.set_category(ids[1], Some("Rua"));
        list.set_done_at(ids[1], true, 200);
        let removed = list.remove(ids[0]).unwrap();
        list.remove_category("Casa");
        list.restore(removed);
        assert_eq!(list.get(ids[0]).unwrap().category.as_deref(), Some("Casa"));
        assert_eq!(list.categories(), ["Casa", "Rua"]);

        let cleared = list.clear_done();
        list.remove_category("rua");
        list.restore_done(cleared);
        assert_eq!(list.get(ids[1]).unwrap().category.as_deref(), Some("Rua"));
        assert_eq!(list.categories(), ["Casa", "Rua"]);
    }

    #[test]
    fn set_description_trims_end_only() {
        let (mut list, ids) = list_with(&["a"]);
        let text = "  linha 1\n\n  linha 2  \n![imagem](abc.png)\n \n\t";
        assert!(list.set_description(ids[0], text));
        assert_eq!(
            list.get(ids[0]).unwrap().description,
            "  linha 1\n\n  linha 2  \n![imagem](abc.png)"
        );
        assert!(list.set_description(ids[0], "   "));
        assert_eq!(list.get(ids[0]).unwrap().description, "");
        assert!(!list.set_description(999, "x"));
    }

    #[test]
    fn task_json_omits_empty_details() {
        let (mut list, ids) = list_with(&["a", "b"]);
        let v = serde_json::to_value(&list).unwrap();
        let t = &v["pending"][0];
        assert_eq!(t["priority"], "baixa");
        assert!(t.get("due").is_none());
        assert!(t.get("category").is_none());
        assert!(t.get("description").is_none());
        assert_eq!(v["categories"], serde_json::json!([]));

        list.set_priority(ids[1], Priority::Alta);
        list.set_due(ids[1], Some("2026-12-25"));
        list.set_category(ids[1], Some("Casa"));
        list.set_description(ids[1], "texto\n![imagem](abc.png)");
        let v = serde_json::to_value(&list).unwrap();
        let t = &v["pending"][1];
        assert_eq!(t["priority"], "alta");
        assert_eq!(t["due"], "2026-12-25");
        assert_eq!(t["category"], "Casa");
        assert_eq!(t["description"], "texto\n![imagem](abc.png)");
        assert_eq!(v["categories"], serde_json::json!(["Casa"]));

        let back: TaskList = serde_json::from_value(v).unwrap();
        assert_eq!(back, list);
    }

    #[test]
    fn version_1_json_migrates() {
        let json = r#"{
            "version": 1,
            "next_id": 3,
            "pending": [{"id": 1, "text": "a", "created_at": 10, "completed_at": null}],
            "done": [{"id": 2, "text": "b", "created_at": 11, "completed_at": 12}]
        }"#;
        let mut list: TaskList = serde_json::from_str(json).unwrap();
        list.normalize();
        assert_eq!(list.version, 2);
        assert!(list.categories().is_empty());
        for t in list.pending().iter().chain(list.done()) {
            assert_eq!(t.priority, Priority::Baixa);
            assert_eq!((t.due.as_ref(), t.category.as_ref()), (None, None));
            assert_eq!(t.description, "");
        }
        let v = serde_json::to_value(&list).unwrap();
        assert_eq!(v["version"], 2);
    }

    #[test]
    fn normalize_cleans_details() {
        let json = r#"{"version":2,"next_id":5,
            "categories": ["  casa ", "Casa", "", "Trabalho", "trabalho"],
            "pending": [
                {"id": 1, "text": "a", "created_at": 1, "due": "2023-02-29",
                 "category": "CASA", "priority": "urgente"},
                {"id": 2, "text": "b", "created_at": 1, "due": "2024-02-29",
                 "category": "  Nova   categoria ", "priority": "alta"},
                {"id": 3, "text": "c", "created_at": 1, "category": "   ", "priority": 3}
            ],
            "done": [{"id": 4, "text": "d", "created_at": 1, "completed_at": 2,
                      "due": "amanhã", "category": "Ética", "priority": "media"}]}"#;
        let mut list: TaskList = serde_json::from_str(json).unwrap();
        list.normalize();
        assert_eq!(list.categories(), ["casa", "Ética", "Nova categoria", "Trabalho"]);
        let get = |id| list.get(id).unwrap();
        assert_eq!(get(1).due, None);
        assert_eq!(get(1).category.as_deref(), Some("casa"));
        assert_eq!(get(1).priority, Priority::Baixa);
        assert_eq!(get(2).due.as_deref(), Some("2024-02-29"));
        assert_eq!(get(2).category.as_deref(), Some("Nova categoria"));
        assert_eq!(get(2).priority, Priority::Alta);
        assert_eq!(get(3).category, None);
        assert_eq!(get(3).priority, Priority::Baixa);
        assert_eq!(get(4).due, None);
        assert_eq!(get(4).category.as_deref(), Some("Ética"));
        assert_eq!(get(4).priority, Priority::Media);

        // Idempotente.
        let before = list.clone();
        list.normalize();
        assert_eq!(list, before);
    }
}

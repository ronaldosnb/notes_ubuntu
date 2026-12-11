//! Modelo de dados das atividades (sem dependência de GTK).
//!
//! `TaskList` guarda duas listas:
//! - `pending`: atividades pendentes, na ordem escolhida pelo usuário;
//! - `done`: atividades concluídas, da mais recente para a mais antiga.
//!
//! Invariantes (garantidas pela API e restauradas por [`TaskList::normalize`]):
//! - IDs são únicos entre as duas listas e sempre menores que `next_id`;
//! - `completed_at` é `Some(..)` se e somente se a atividade está em `done`.
#![allow(dead_code)] // parte da API ainda não é usada pelo main.rs

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub type TaskId = u64;

/// Versão atual do formato JSON.
pub const FORMAT_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: TaskId,
    pub text: String,
    /// Segundos Unix.
    pub created_at: i64,
    /// `Some(..)` se e somente se a atividade está em `done`.
    #[serde(default)]
    pub completed_at: Option<i64>,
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
        match self
            .pending
            .iter_mut()
            .chain(self.done.iter_mut())
            .find(|t| t.id == id)
        {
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
            task.completed_at.get_or_insert(task.created_at);
            self.done.push(task);
        }
    }

    /// Restaura as invariantes depois de carregar de disco: versão atual,
    /// `next_id` acima de todos os ids, ids duplicados renumerados e
    /// `completed_at` coerente com a lista onde a atividade está.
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
        assert_eq!(v["version"], 1);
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
}

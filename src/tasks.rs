//! The to-do list: the vault's tasks in `<vault>/.notefy/tasks.md`, one checklist line each
//! (`- [ ]` open, `- [/]` in progress, `- [x]` completed). Hidden, so never shared. No UI.

use std::{fs, io, path::Path};

const FILE: &str = ".notefy/tasks.md";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    Open,
    InProgress,
    Completed,
}

impl Status {
    pub const ALL: [Self; 3] = [Self::Open, Self::InProgress, Self::Completed];

    pub fn label(self) -> &'static str {
        ["Open", "In progress", "Completed"][self as usize]
    }

    fn mark(self) -> &'static str {
        ["- [ ] ", "- [/] ", "- [x] "][self as usize]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    /// Unique whatever the case: `{name}` in a note means this task.
    pub name: String,
    pub status: Status,
}

/// The task called `name`.
pub fn find<'a>(tasks: &'a [Task], name: &str) -> Option<&'a Task> {
    let name = name.trim().to_lowercase();
    tasks.iter().find(|t| t.name.to_lowercase() == name)
}

/// Add an open task per line of `text`; those there already are left alone. How many were added.
pub fn add(tasks: &mut Vec<Task>, text: &str) -> usize {
    let before = tasks.len();
    for line in text.lines() {
        push(tasks, line, Status::Open);
    }
    tasks.len() - before
}

fn push(tasks: &mut Vec<Task>, line: &str, status: Status) {
    // a list copied from a note
    let line = line.trim();
    let name = ["- [ ] ", "- [/] ", "- [x] ", "- [X] ", "- ", "* ", "+ "]
        .iter()
        .find_map(|m| line.strip_prefix(m))
        .unwrap_or(line);
    // braces would end a reference early
    let name = name.replace(['{', '}'], "");
    let name = name.trim();
    if !name.is_empty() && find(tasks, name).is_none() {
        tasks.push(Task {
            name: name.into(),
            status,
        });
    }
}

pub fn load(vault: &Path) -> io::Result<Vec<Task>> {
    let text = match fs::read_to_string(vault.join(FILE)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        other => other?,
    };
    let mut tasks = vec![];
    for line in text.lines() {
        let line = line.trim();
        let status = Status::ALL
            .into_iter()
            .find(|s| line.to_lowercase().starts_with(s.mark()));
        push(&mut tasks, line, status.unwrap_or(Status::Open));
    }
    Ok(tasks)
}

pub fn save(vault: &Path, tasks: &[Task]) -> io::Result<()> {
    let file = vault.join(FILE);
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let lines = tasks
        .iter()
        .map(|t| format!("{}{}\n", t.status.mark(), t.name));
    fs::write(file, lines.collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_are_added_kept_and_found() {
        let v = std::env::temp_dir().join(format!("notefy-tasks-{}", std::process::id()));
        let _ = fs::remove_dir_all(&v);
        assert_eq!(load(&v).unwrap(), []);
        let mut t = vec![];
        assert_eq!(add(&mut t, "Büro {a}\r\n\n- [x] two\n  BÜRO a \n{}"), 2);
        t[1].status = Status::Completed;
        assert_eq!(add(&mut t, "three"), 1);
        t[2].status = Status::InProgress;
        save(&v, &t).unwrap();
        assert_eq!(load(&v).unwrap(), t);
        assert_eq!(find(&t, " bÜRO A ").unwrap().status, Status::Open);
        assert!(find(&t, "").is_none());
        // a line written by hand isn't lost
        fs::write(v.join(FILE), "- [X] done\nby hand").unwrap();
        let t = load(&v).unwrap();
        assert_eq!(
            (t[0].status, t[1].status),
            (Status::Completed, Status::Open)
        );
        fs::write(v.join(FILE), [0xff]).unwrap();
        assert!(load(&v).is_err()); // unreadable is not empty: it would be overwritten
        fs::remove_dir_all(&v).unwrap();
    }
}

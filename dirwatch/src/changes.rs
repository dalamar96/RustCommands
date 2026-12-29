//! Combines the many raw events that a single action causes.

use crate::events::Action;

#[derive(Debug, PartialEq)]
pub enum Kind {
    Created,
    Modified,
    /// Deleted and created again, which is how many editors save.
    Replaced,
    Deleted,
    /// Created and deleted again.
    Brief,
    Renamed(String),
}

#[derive(Debug, PartialEq)]
pub struct Change {
    pub kind: Kind,
    pub path: String,
}

pub fn add(changes: &mut Vec<Change>, action: Action, path: String) {
    let previous = changes.iter_mut().rfind(|c| c.path == path);
    let kind = match (action, previous) {
        (Action::Modified, Some(c)) if !matches!(c.kind, Kind::Deleted | Kind::Brief) => return,
        (Action::Created, Some(c)) if c.kind == Kind::Deleted => {
            c.kind = Kind::Replaced;
            return;
        }
        (Action::Deleted, Some(c)) if matches!(c.kind, Kind::Created | Kind::Modified | Kind::Replaced) => {
            c.kind = if c.kind == Kind::Created { Kind::Brief } else { Kind::Deleted };
            return;
        }
        (Action::Created, _) => Kind::Created,
        (Action::Modified, _) => Kind::Modified,
        (Action::Deleted, _) => Kind::Deleted,
        (Action::Renamed { from }, _) => Kind::Renamed(from),
    };
    changes.push(Change { kind, path });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combine(actions: Vec<Action>) -> Vec<Kind> {
        let mut changes = Vec::new();
        for action in actions {
            add(&mut changes, action, "x".into());
        }
        changes.into_iter().map(|c| c.kind).collect()
    }

    #[test]
    fn combines_events() {
        use Action::*;
        assert_eq!(combine(vec![Created, Modified, Modified]), [Kind::Created]);
        assert_eq!(combine(vec![Modified, Modified]), [Kind::Modified]);
        assert_eq!(combine(vec![Created, Modified, Deleted]), [Kind::Brief]);
        assert_eq!(combine(vec![Deleted, Created, Modified]), [Kind::Replaced]);
        assert_eq!(combine(vec![Modified, Deleted]), [Kind::Deleted]);
        assert_eq!(combine(vec![Renamed { from: "y".into() }, Modified]), [Kind::Renamed("y".into())]);
    }
}

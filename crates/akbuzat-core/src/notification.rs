//! A notification ID belongs to one running application.
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Notification {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    pub action: Option<NotificationAction>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum NotificationAction {
    OpenUrl { path: String },
    OpenWindow { path: String },
}

pub fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 128 && !id.contains(char::is_control)
}

impl Notification {
    pub fn valid(&self) -> bool {
        valid_id(&self.id)
            && !self.title.trim().is_empty()
            && self.title.chars().count() <= 128
            && !self.title.contains(char::is_control)
            && self.body.chars().count() <= 2048
            && !self.body.contains('\0')
            && self.action.as_ref().is_none_or(|action| match action {
                NotificationAction::OpenUrl { path } => {
                    path.starts_with('/')
                        && !path.starts_with("//")
                        && path.len() <= 1024
                        && !path.contains('\\')
                        && !path.contains(char::is_control)
                }
                NotificationAction::OpenWindow { path } => {
                    crate::window::validate_window_path(path)
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_url_keeps_space_support_while_open_window_validates_window_path() {
        let with_space = Notification {
            id: "report".into(),
            title: "Done".into(),
            body: String::new(),
            action: Some(NotificationAction::OpenUrl {
                path: "/files/My Report".into(),
            }),
        };
        assert!(with_space.valid());

        let win_with_space = Notification {
            id: "report".into(),
            title: "Done".into(),
            body: String::new(),
            action: Some(NotificationAction::OpenWindow {
                path: "/files/My Report".into(),
            }),
        };
        assert!(!win_with_space.valid());
    }
}

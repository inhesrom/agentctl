//! The "sign in to a new account" form (`agentctl <tool> login`).

use super::input::Input;
use crate::tools::{ALL_TOOLS, Tool};
use ratatui::crossterm::event::{KeyCode, KeyEvent};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Tool,
    Name,
    Provider,
    Headless,
    Switch,
    Force,
    Args,
}

/// What a key did to the form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormKey {
    Handled,
    Submit,
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginForm {
    pub tool: Tool,
    pub name: Input,
    /// pi only.
    pub provider: Input,
    /// pi providers seen in auth.json or saved accounts, offered as suggestions.
    pub known_providers: Vec<String>,
    /// `--headless`: device code / copy-paste sign-in, no browser on this machine.
    pub headless: bool,
    /// `--switch`: make the new account the active login afterwards.
    pub switch: bool,
    /// `--force`: replace an existing account with the same name.
    pub force: bool,
    /// Extra arguments for the tool's own login command.
    pub args: Input,
    pub focus: Field,
    /// Why the form cannot be submitted (shown after a refused Enter).
    pub error: Option<String>,
}

impl LoginForm {
    pub fn new(tool: Tool, known_providers: Vec<String>) -> LoginForm {
        let provider = known_providers
            .first()
            .cloned()
            .unwrap_or_else(|| "anthropic".into());
        LoginForm {
            tool,
            name: Input::default(),
            provider: Input::new(&provider),
            known_providers,
            headless: false,
            switch: false,
            force: false,
            args: Input::default(),
            focus: Field::Name,
            error: None,
        }
    }

    /// Fields in display order (the provider only for pi).
    pub fn fields(&self) -> Vec<Field> {
        let mut f = vec![Field::Tool, Field::Name];
        if self.tool == Tool::Pi {
            f.push(Field::Provider);
        }
        f.extend([Field::Headless, Field::Switch, Field::Force, Field::Args]);
        f
    }

    fn move_focus(&mut self, delta: isize) {
        let fields = self.fields();
        let i = fields.iter().position(|f| *f == self.focus).unwrap_or(0) as isize;
        let n = fields.len() as isize;
        self.focus = fields[((i + delta) % n + n) as usize % n as usize];
    }

    fn cycle_tool(&mut self, delta: isize) {
        let i = ALL_TOOLS.iter().position(|t| *t == self.tool).unwrap_or(0) as isize;
        let n = ALL_TOOLS.len() as isize;
        self.tool = ALL_TOOLS[((i + delta) % n + n) as usize % n as usize];
    }

    /// The pi provider to sign in to (`None` for other tools).
    pub fn provider(&self) -> Option<String> {
        (self.tool == Tool::Pi).then(|| self.provider.text().trim().to_string())
    }

    pub fn on_key(&mut self, key: KeyEvent) -> FormKey {
        self.error = None;
        match key.code {
            KeyCode::Esc => return FormKey::Cancel,
            KeyCode::Enter => return FormKey::Submit,
            KeyCode::Tab | KeyCode::Down => self.move_focus(1),
            KeyCode::BackTab | KeyCode::Up => self.move_focus(-1),
            _ => match self.focus {
                Field::Tool => match key.code {
                    KeyCode::Left => self.cycle_tool(-1),
                    KeyCode::Right | KeyCode::Char(' ') => self.cycle_tool(1),
                    _ => {}
                },
                Field::Headless | Field::Switch | Field::Force => {
                    if matches!(key.code, KeyCode::Char(' ' | 'x')) {
                        let flag = match self.focus {
                            Field::Headless => &mut self.headless,
                            Field::Switch => &mut self.switch,
                            _ => &mut self.force,
                        };
                        *flag = !*flag;
                    }
                }
                Field::Name => {
                    self.name.edit(key);
                }
                Field::Provider => {
                    self.provider.edit(key);
                }
                Field::Args => {
                    self.args.edit(key);
                }
            },
        }
        FormKey::Handled
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyModifiers;

    fn k(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    #[test]
    fn navigation_tool_cycling_and_toggles() {
        let mut f = LoginForm::new(Tool::Codex, vec!["openai-codex".into()]);
        assert_eq!(f.focus, Field::Name, "starts on the name");
        assert_eq!(f.provider.text(), "openai-codex", "first known provider");
        assert!(!f.fields().contains(&Field::Provider));
        f.on_key(k(KeyCode::Up));
        assert_eq!(f.focus, Field::Tool);
        f.on_key(k(KeyCode::Right));
        assert_eq!(f.tool, Tool::Pi);
        assert!(f.fields().contains(&Field::Provider));
        f.on_key(k(KeyCode::Right));
        assert_eq!(f.tool, Tool::Claude, "wraps around");
        f.on_key(k(KeyCode::Left));
        assert_eq!(f.tool, Tool::Pi);
        f.on_key(k(KeyCode::Tab));
        f.on_key(k(KeyCode::Char('w')));
        assert_eq!(f.name.text(), "w");
        f.on_key(k(KeyCode::Tab));
        assert_eq!(f.focus, Field::Provider);
        f.on_key(k(KeyCode::Tab));
        f.on_key(k(KeyCode::Char(' ')));
        assert!(f.headless);
        f.on_key(k(KeyCode::Tab));
        f.on_key(k(KeyCode::Char('x')));
        assert!(f.switch);
        f.on_key(k(KeyCode::Tab));
        f.on_key(k(KeyCode::Char(' ')));
        f.on_key(k(KeyCode::Char(' ')));
        assert!(!f.force, "space toggles back");
        f.on_key(k(KeyCode::Tab));
        f.on_key(k(KeyCode::Char('-')));
        assert_eq!(f.args.text(), "-");
        f.on_key(k(KeyCode::Tab));
        assert_eq!(f.focus, Field::Tool, "focus wraps");
        assert_eq!(f.on_key(k(KeyCode::Enter)), FormKey::Submit);
        assert_eq!(f.on_key(k(KeyCode::Esc)), FormKey::Cancel);
    }

    #[test]
    fn no_known_provider_defaults_to_anthropic() {
        let f = LoginForm::new(Tool::Pi, vec![]);
        assert_eq!(f.provider().as_deref(), Some("anthropic"));
        assert_eq!(LoginForm::new(Tool::Claude, vec![]).provider(), None);
    }
}

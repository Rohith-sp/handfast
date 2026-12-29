//! Reads the controls of apps and invokes their actions.

use super::{
    element::{Element, Outcome, name, plain},
    system, window,
};
use crate::{Control, Controls, Error, Result, worker::shorten};
use objc2_application_services::AXError;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const READ_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONTROLS: usize = 2000;
const MAX_TEXT: usize = 2000;

const PRESS: &str = "Press";
/// What pressing a check box is called here, as on other systems.
const TOGGLE: &str = "Toggle";
const SET_FOCUS: &str = "SetFocus";

#[derive(Default)]
pub struct Reader {
    last_id: u64,
    /// The controls from the last reading of each window, by window.
    known: HashMap<String, HashMap<Element, String>>,
}

impl Reader {
    /// Reads the controls of a window in the order the app gives them.
    pub fn controls(&mut self, window: &str) -> Result<Controls> {
        let mut open = window::windows()?;
        self.known
            .retain(|id, _| open.iter().any(|(window, _)| window.id == *id));
        let index = open.iter().position(|(one, _)| one.id == window);
        let (_, top) = open.swap_remove(index.ok_or(Error::Missing("that window"))?);
        let before = self.known.remove(window).unwrap_or_default();
        let mut known = HashMap::new();
        let deadline = Instant::now() + READ_TIMEOUT;
        let mut controls = Controls {
            items: Vec::new(),
            complete: true,
        };
        let mut waiting = vec![(top, 0)];
        while let Some((element, depth)) = waiting.pop() {
            if controls.items.len() == MAX_CONTROLS || Instant::now() > deadline {
                controls.complete = false;
                break;
            }
            // An app can list a control twice, or even inside itself.
            if known.contains_key(&element) {
                continue;
            }
            let id = before.get(&element).cloned().unwrap_or_else(|| {
                self.last_id += 1;
                self.last_id.to_string()
            });
            match describe(&element, id.clone(), depth) {
                Ok((control, whole)) => {
                    controls.items.push(control);
                    controls.complete &= whole;
                }
                // It closed while being read, or its app is not answering.
                Err(_) => {
                    controls.complete = false;
                    continue;
                }
            }
            match element.elements("AXChildren") {
                Ok(children) => {
                    waiting.extend(children.into_iter().rev().map(|child| (child, depth + 1)));
                }
                Err(_) => controls.complete = false,
            }
            known.insert(element, id);
        }
        self.known.insert(window.to_owned(), known);
        Ok(controls)
    }

    pub fn invoke(&self, control: &str, action: &str) -> Result<()> {
        let (element, _) = self
            .known
            .values()
            .flatten()
            .find(|(_, id)| *id == control)
            .ok_or(Error::Missing("that control"))?;
        // Also finds out whether the control still exists.
        let offered = element.actions().map_err(|error| match error {
            AXError::InvalidUIElement => Error::Missing("that control"),
            error => system("could not read the control's actions", name(error)),
        })?;
        let result = if action == SET_FOCUS {
            element.set_flag("AXFocused", true)
        } else {
            let wanted = format!("AX{}", if action == TOGGLE { PRESS } else { action });
            if !offered.contains(&wanted) {
                return Err(Error::Missing("that action for this control"));
            }
            element.perform(&wanted)
        };
        // An app can act and still answer late or not at all, for example while
        // it shows a dialog. Trying again could do the action twice.
        result.map_err(|error| match error {
            AXError::InvalidUIElement => Error::Missing("that control"),
            error => system("the action may or may not have happened", name(error)),
        })
    }
}

/// The control, and whether nothing about it is left out.
fn describe(element: &Element, id: String, depth: usize) -> Outcome<(Control, bool)> {
    let role = element.text("AXRole")?;
    // Most controls have no subrole. Without a clear answer the control is left
    // out, because it could be a password box.
    let subrole = match element.text("AXSubrole") {
        Err(AXError::NoValue | AXError::AttributeUnsupported) => String::new(),
        subrole => subrole?,
    };
    let described = element.text("AXRoleDescription").unwrap_or_default();
    // Qt gives no subrole, only the description, which is in the user's language.
    let mut password = role == "AXSecureTextField"
        || subrole == "AXSecureTextField"
        || described == "secure text field";
    let checkable = role == "AXCheckBox" || role == "AXRadioButton";
    let (mut value, mut checked, mut whole) = (None, None, true);
    if !password {
        match element.get("AXValue") {
            Ok(found) => {
                let (text, number) = plain(&found);
                if checkable {
                    checked = number.map(|number| number == 1.0);
                } else if text.as_deref().is_some_and(is_masked) {
                    password = true;
                } else if let Some(text) = text {
                    let units: Vec<u16> = text.encode_utf16().collect();
                    let (text, all) = shorten(&units, MAX_TEXT);
                    (value, whole) = (Some(text), all);
                }
            }
            Err(AXError::NoValue | AXError::AttributeUnsupported) => {}
            Err(_) => whole = false,
        }
    }
    let text = |attribute| element.text(attribute).ok().filter(|text| !text.is_empty());
    let mut actions: Vec<String> = element
        .actions()
        .unwrap_or_default()
        .iter()
        // Actions that an app made up have long descriptions instead of names.
        .filter_map(|action| action.strip_prefix("AX"))
        .map(|action| match action {
            PRESS if role == "AXCheckBox" => TOGGLE.to_owned(),
            action => action.to_owned(),
        })
        .collect();
    if element.can_set("AXFocused") {
        actions.push(SET_FOCUS.to_owned());
    }
    let control = Control {
        id,
        depth,
        name: text("AXTitle")
            .or_else(|| text("AXDescription"))
            .unwrap_or_default(),
        value,
        enabled: element.flag("AXEnabled").unwrap_or(true),
        focused: element.flag("AXFocused").unwrap_or(false),
        checked,
        role: if password {
            crate::PASSWORD.into()
        } else {
            Some(described)
                .filter(|text| !text.is_empty())
                .unwrap_or(role)
        },
        actions,
    };
    Ok((control, whole))
}

/// Whether this is what a password box shows. Even the dots tell too much,
/// because they show the length.
fn is_masked(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| matches!(c, '•' | '●' | '⦁' | '∙' | '*'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_dots_are_recognized() {
        assert!(is_masked("••••••") && is_masked("***"));
        assert!(!is_masked("") && !is_masked("• item") && !is_masked("a"));
    }
}

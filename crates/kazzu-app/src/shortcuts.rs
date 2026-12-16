use std::collections::BTreeMap;

use slint::platform::Key;

pub(crate) type Bindings = BTreeMap<String, String>;

pub(crate) struct Action {
    pub id: &'static str,
    #[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
    pub title: &'static str,
    pub default: &'static str,
}

pub(crate) const ACTIONS: [Action; 7] = [
    Action {
        id: "search",
        title: "Abrir busca",
        default: "Ctrl+K",
    },
    Action {
        id: "play_pause",
        title: "Reproduzir ou pausar",
        default: "Space",
    },
    Action {
        id: "previous",
        title: "Faixa anterior",
        default: "J",
    },
    Action {
        id: "next",
        title: "Próxima faixa",
        default: "L",
    },
    Action {
        id: "shuffle",
        title: "Alternar aleatório",
        default: "S",
    },
    Action {
        id: "repeat",
        title: "Alternar repetição",
        default: "R",
    },
    Action {
        id: "back",
        title: "Voltar ou fechar painel",
        default: "Esc",
    },
];

const MODIFIERS: [&str; 4] = ["Ctrl", "Alt", "Shift", "Super"];

const SPECIAL: &[(Key, &str, &str)] = &[
    (Key::Space, "Space", "Espaço"),
    (Key::Escape, "Esc", "Esc"),
    (Key::Backspace, "Backspace", "Backspace"),
    (Key::Delete, "Delete", "Delete"),
    (Key::Insert, "Insert", "Insert"),
    (Key::Home, "Home", "Home"),
    (Key::End, "End", "End"),
    (Key::PageUp, "PageUp", "Page Up"),
    (Key::PageDown, "PageDown", "Page Down"),
    (Key::LeftArrow, "Left", "←"),
    (Key::RightArrow, "Right", "→"),
    (Key::UpArrow, "Up", "↑"),
    (Key::DownArrow, "Down", "↓"),
    (Key::F1, "F1", "F1"),
    (Key::F2, "F2", "F2"),
    (Key::F3, "F3", "F3"),
    (Key::F4, "F4", "F4"),
    (Key::F5, "F5", "F5"),
    (Key::F6, "F6", "F6"),
    (Key::F7, "F7", "F7"),
    (Key::F8, "F8", "F8"),
    (Key::F9, "F9", "F9"),
    (Key::F10, "F10", "F10"),
    (Key::F11, "F11", "F11"),
    (Key::F12, "F12", "F12"),
];

impl Action {
    pub fn binding<'a>(&self, bindings: &'a Bindings) -> &'a str {
        bindings.get(self.id).map_or(self.default, String::as_str)
    }
}

fn key_char(key: &str) -> Option<char> {
    let mut chars = key.chars();
    let first = chars.next()?;
    if chars.next().is_some() || !(first.is_ascii_graphic() || first.is_alphabetic()) {
        return None;
    }
    let mut upper = first.to_uppercase();
    let key = upper.next()?;
    upper.next().is_none().then_some(key)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn chord(text: &str, modifiers: [bool; 4]) -> Option<String> {
    let mut chars = text.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    let mut result = String::new();
    for (name, enabled) in MODIFIERS.into_iter().zip(modifiers) {
        if enabled {
            result.push_str(name);
            result.push('+');
        }
    }
    if let Some((_, name, _)) = SPECIAL.iter().find(|(key, _, _)| char::from(*key) == c) {
        result.push_str(name);
    } else if c == '+' {
        result.push_str("Plus");
    } else {
        result.push(key_char(text)?);
    }
    Some(result)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn find_action(bindings: &Bindings, chord: &str) -> Option<&'static Action> {
    ACTIONS
        .iter()
        .find(|action| !chord.is_empty() && action.binding(bindings) == chord)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn label(binding: &str) -> String {
    if binding.is_empty() {
        return "Sem atalho".into();
    }
    binding
        .split('+')
        .map(|part| {
            if part == "Plus" {
                "+"
            } else {
                SPECIAL
                    .iter()
                    .find(|(_, name, _)| *name == part)
                    .map_or(part, |(_, _, label)| *label)
            }
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn change(bindings: &mut Bindings, id: &str, value: Option<&str>) -> Result<(), String> {
    if id.is_empty() {
        bindings.clear();
        return Ok(());
    }
    let action = ACTIONS
        .iter()
        .find(|action| action.id == id)
        .ok_or("Ação desconhecida.")?;
    let value = value.unwrap_or(action.default);
    if let Some(existing) = find_action(bindings, value).filter(|existing| existing.id != id) {
        return Err(format!("Esse atalho já é usado em “{}”.", existing.title));
    }
    if value == action.default {
        bindings.remove(id);
    } else {
        bindings.insert(id.into(), value.into());
    }
    Ok(())
}

pub(crate) fn sanitize(bindings: &mut Bindings) {
    bindings.retain(|id, chord| {
        ACTIONS
            .iter()
            .any(|action| action.id == id && action.default != chord)
            && valid(chord)
    });
    // Give the action's default priority when repairing a manually edited file.
    while let Some(conflict) = ACTIONS.iter().find(|action| {
        let chord = action.binding(bindings);
        bindings.contains_key(action.id)
            && !chord.is_empty()
            && ACTIONS
                .iter()
                .any(|other| other.id != action.id && other.binding(bindings) == chord)
    }) {
        bindings.remove(conflict.id);
    }
}

fn valid(chord: &str) -> bool {
    if chord.is_empty() {
        return true;
    }
    let mut key = chord;
    for modifier in MODIFIERS {
        if let Some(rest) = key
            .strip_prefix(modifier)
            .and_then(|rest| rest.strip_prefix('+'))
        {
            key = rest;
        }
    }
    if chord == "Backspace" {
        return false;
    }
    key == "Plus"
        || (key != "+" && key_char(key).is_some_and(|c| key.starts_with(c)))
        || SPECIAL.iter().any(|(_, name, _)| *name == key)
}

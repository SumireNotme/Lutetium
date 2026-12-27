//! Registrations live on the engine message thread. Reserve new chords
//! before retiring old ones, including when swapping two actions.
use common::Shortcut;
use windows_sys::Win32::{Foundation::HWND, UI::Input::KeyboardAndMouse::*};
#[derive(Clone, Copy)]
pub enum Action {
    Lock,
    Exclude,
}
const ACTIONS: [Action; 2] = [Action::Lock, Action::Exclude];
struct Binding {
    window: HWND,
    id: i32,
    chord: Shortcut,
}
impl Drop for Binding {
    fn drop(&mut self) {
        unsafe {
            UnregisterHotKey(self.window, self.id);
        }
    }
}
pub struct Registry {
    window: HWND,
    bindings: Vec<Binding>,
    keys: [Shortcut; 2],
}
impl Registry {
    pub fn start(window: HWND, keys: [Shortcut; 2]) -> Self {
        let mut r = Self {
            window,
            bindings: vec![],
            keys,
        };
        for k in keys {
            r.reserve(k);
        }
        r
    }
    fn reserve(&mut self, chord: Shortcut) -> bool {
        if self.bindings.iter().any(|b| b.chord == chord) {
            return true;
        }
        let id = (100..)
            .find(|i| self.bindings.iter().all(|b| b.id != *i))
            .unwrap();
        if unsafe { RegisterHotKey(self.window, id, chord.modifiers | MOD_NOREPEAT, chord.key) }
            == 0
        {
            return false;
        }
        self.bindings.push(Binding {
            window: self.window,
            id,
            chord,
        });
        true
    }
    pub fn prepare(&mut self, keys: [Shortcut; 2]) -> bool {
        for k in keys {
            if !self.reserve(k) && !self.keys.contains(&k) {
                self.commit(self.keys);
                return false;
            }
        }
        true
    }
    pub fn commit(&mut self, keys: [Shortcut; 2]) {
        self.bindings.retain(|b| keys.contains(&b.chord));
        self.keys = keys;
    }
    pub fn available(&self) -> [bool; 2] {
        self.keys
            .map(|k| self.bindings.iter().any(|b| b.chord == k))
    }
    pub fn action(&self, id: i32, param: isize) -> Option<Action> {
        let b = self.bindings.iter().find(|b| {
            b.id == id
                && b.chord.modifiers == param as u32 & 15
                && b.chord.key == (param as u32 >> 16)
        })?;
        self.keys
            .iter()
            .position(|k| *k == b.chord)
            .map(|i| ACTIONS[i])
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn conflicts_and_swaps() {
        let a = Shortcut {
            modifiers: 7,
            key: 119,
        };
        let b = Shortcut {
            modifiers: 7,
            key: 120,
        };
        let h = std::ptr::null_mut();
        let mut r = Registry::start(h, [a, b]);
        assert_eq!(r.available(), [true, true]);
        assert!(r.prepare([b, a]));
        r.commit([b, a]);
        assert!(matches!(
            r.action(100, 119 << 16 | 7),
            Some(Action::Exclude)
        ));
        let mut other = Registry::start(h, common::defaults());
        assert!(!other.prepare([a, b]));
        assert_eq!(r.available(), [true, true]);
    }
}

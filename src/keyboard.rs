//! Bounded USB boot-keyboard translation. UI and repeat run on the player thread.
//!
//! Mission 85: libogc's KEYBOARD_GetEvent reports the raw USB HID usage code of every key in the boot report (and the
//! eight modifier bits as codes 224-231), plus the driver's modifier state (Shift / Ctrl / Alt / Caps Lock / Num Lock
//! bits, see wiikeyboard/keyboard.h). M85 adds the keys that were detected but dropped before (number pad, Num Lock,
//! Print Screen, Scroll Lock, Pause, Menu, Windows keys) and the per-key remapping of the USB Keyboard profile
//! (gamepad::Profile::usb_map). Every logical output key is reference counted: two physical keys sending the same key
//! give one KeyDown and one KeyUp, and nothing is sent twice.
use crate::gamepad::Binding;
use ruffle_core::events::{KeyDescriptor, KeyLocation, LogicalKey, MouseButton, NamedKey, PhysicalKey, PlayerEvent, TextControlCode};
use std::time::{Duration, Instant};

pub const SHIFT: u16 = 7;
pub const CTRL: u16 = 0x30;
pub const ALT: u16 = 0xc0;
pub const CAPS: u16 = 8;
/// Mission 85: libogc MOD_NUMLOCK (toggled by the driver on each Num Lock press; it also sets the keyboard's LED).
pub const NUMLOCK: u16 = 0x200;

pub fn descriptor(code: u8, symbol: u16, mods: u16) -> Option<KeyDescriptor> {
    use PhysicalKey as P;
    use NamedKey as N;
    const LETTERS: [P; 26] = [P::KeyA,P::KeyB,P::KeyC,P::KeyD,P::KeyE,P::KeyF,P::KeyG,P::KeyH,P::KeyI,P::KeyJ,P::KeyK,P::KeyL,P::KeyM,P::KeyN,P::KeyO,P::KeyP,P::KeyQ,P::KeyR,P::KeyS,P::KeyT,P::KeyU,P::KeyV,P::KeyW,P::KeyX,P::KeyY,P::KeyZ];
    const DIGITS: [P;10] = [P::Digit1,P::Digit2,P::Digit3,P::Digit4,P::Digit5,P::Digit6,P::Digit7,P::Digit8,P::Digit9,P::Digit0];
    let shift=mods & SHIFT != 0;
    let (physical_key,logical_key)=if (4..30).contains(&code) {
        let c=(b'a'+code-4) as char;
        (LETTERS[(code-4) as usize],LogicalKey::Character(if shift ^ (mods & CAPS != 0) {c.to_ascii_uppercase()} else {c}))
    } else if (30..40).contains(&code) {
        let c=if shift {b"!@#$%^&*()"}else{b"1234567890"}[(code-30) as usize] as char;
        (DIGITS[(code-30) as usize],LogicalKey::Character(c))
    } else {
        let named=|p,n|(p,LogicalKey::Named(n));
        match code {
            40=>named(P::Enter,N::Enter),41=>named(P::Escape,N::Escape),42=>named(P::Backspace,N::Backspace),43=>named(P::Tab,N::Tab),
            44=>(P::Space,LogicalKey::Character(' ')),
            45..=56=>{
                let table=[(P::Minus,'-','_'),(P::Equal,'=','+'),(P::BracketLeft,'[','{'),(P::BracketRight,']','}'),(P::Backslash,'\\','|'),(P::IntlBackslash,'#','~'),(P::Semicolon,';',':'),(P::Quote,'\'','"'),(P::Backquote,'`','~'),(P::Comma,',','<'),(P::Period,'.','>'),(P::Slash,'/','?')];
                let (p,a,b)=table[(code-45) as usize];(p,LogicalKey::Character(if shift {b}else{a}))
            },
            57=>named(P::CapsLock,N::CapsLock),
            58..=69=>{let ps=[P::F1,P::F2,P::F3,P::F4,P::F5,P::F6,P::F7,P::F8,P::F9,P::F10,P::F11,P::F12];let ns=[N::F1,N::F2,N::F3,N::F4,N::F5,N::F6,N::F7,N::F8,N::F9,N::F10,N::F11,N::F12];named(ps[(code-58)as usize],ns[(code-58)as usize])},
            // Mission 85: Print Screen (Flash has no key code for it: Ruffle sends nothing), Scroll Lock, Pause.
            70=>named(P::PrintScreen,N::PrintScreen),71=>named(P::ScrollLock,N::ScrollLock),72=>named(P::Pause,N::Pause),
            73=>named(P::Insert,N::Insert),75=>named(P::PageUp,N::PageUp),78=>named(P::PageDown,N::PageDown),74=>named(P::Home,N::Home),76=>named(P::Delete,N::Delete),77=>named(P::End,N::End),
            79=>named(P::ArrowRight,N::ArrowRight),80=>named(P::ArrowLeft,N::ArrowLeft),81=>named(P::ArrowDown,N::ArrowDown),82=>named(P::ArrowUp,N::ArrowUp),
            // Mission 85: the number pad. Its own physical keys (never the main row's): with Num Lock on the digits and
            // the decimal point (Flash NUMPAD_0..9 / NUMPAD_DECIMAL), with Num Lock off their navigation keys, as a
            // PC Flash Player does. / * - + and Enter are the same either way.
            83=>named(P::NumLock,N::NumLock),
            84=>(P::NumpadDivide,LogicalKey::Character('/')),85=>(P::NumpadMultiply,LogicalKey::Character('*')),
            86=>(P::NumpadSubtract,LogicalKey::Character('-')),87=>(P::NumpadAdd,LogicalKey::Character('+')),
            88=>named(P::NumpadEnter,N::Enter),
            89..=99=>{
                let ps=[P::Numpad1,P::Numpad2,P::Numpad3,P::Numpad4,P::Numpad5,P::Numpad6,P::Numpad7,P::Numpad8,P::Numpad9,P::Numpad0,P::NumpadDecimal];
                let off=[N::End,N::ArrowDown,N::PageDown,N::ArrowLeft,N::Clear,N::ArrowRight,N::Home,N::ArrowUp,N::PageUp,N::Insert,N::Delete];
                let i=(code-89) as usize;
                (ps[i],if mods & NUMLOCK != 0 {LogicalKey::Character(b"1234567890."[i] as char)} else {LogicalKey::Named(off[i])})
            },
            101=>named(P::ContextMenu,N::ContextMenu),
            224=>named(P::ControlLeft,N::Control),225=>named(P::ShiftLeft,N::Shift),226=>named(P::AltLeft,N::Alt),227=>named(P::SuperLeft,N::Super),
            228=>named(P::ControlRight,N::Control),229=>named(P::ShiftRight,N::Shift),230=>named(P::AltRight,N::Alt),231=>named(P::SuperRight,N::Super),
            _ if (0x20..0xf000).contains(&symbol)=> (P::Unknown,LogicalKey::Character(char::from_u32(symbol as u32)?)),
            _=>return None,
        }
    };
    let key_location=match code {224..=227=>KeyLocation::Left,228..=231=>KeyLocation::Right,83..=99=>KeyLocation::Numpad,_=>KeyLocation::Standard};
    Some(KeyDescriptor{physical_key,logical_key,key_location})
}

pub fn text_event(key: KeyDescriptor, mods: u16) -> Option<PlayerEvent> {
    use PhysicalKey as P;
    use TextControlCode as T;
    let shift=mods & SHIFT != 0;let ctrl=mods & CTRL != 0;
    let control=match key.physical_key {
        P::Backspace=>Some(if ctrl {T::BackspaceWord}else{T::Backspace}),
        P::Delete=>Some(if ctrl {T::DeleteWord}else{T::Delete}),P::Enter|P::NumpadEnter=>Some(T::Enter),
        P::KeyA if ctrl=>Some(T::SelectAll),
        P::ArrowLeft=>Some(match (shift,ctrl) {(false,false)=>T::MoveLeft,(true,false)=>T::SelectLeft,(false,true)=>T::MoveLeftWord,(true,true)=>T::SelectLeftWord}),
        P::ArrowRight=>Some(match (shift,ctrl) {(false,false)=>T::MoveRight,(true,false)=>T::SelectRight,(false,true)=>T::MoveRightWord,(true,true)=>T::SelectRightWord}),
        P::Home=>Some(match (shift,ctrl) {(false,false)=>T::MoveLeftLine,(true,false)=>T::SelectLeftLine,(false,true)=>T::MoveLeftDocument,(true,true)=>T::SelectLeftDocument}),
        P::End=>Some(match (shift,ctrl) {(false,false)=>T::MoveRightLine,(true,false)=>T::SelectRightLine,(false,true)=>T::MoveRightDocument,(true,true)=>T::SelectRightDocument}),
        _=>None,
    };
    if let Some(code)=control {return Some(PlayerEvent::TextControl{code});}
    if mods & (CTRL|ALT)==0 {if let LogicalKey::Character(codepoint)=key.logical_key {return Some(PlayerEvent::TextInput{codepoint});}}
    None
}

/// Mission 85: modifier keys (pressed before, released after the other keys of one press).
fn is_modifier(code: u8) -> bool {
    code >= 224
}
/// Keys that never auto-repeat: modifiers and the lock keys.
fn no_repeat(code: u8) -> bool {
    matches!(code, 57 | 71 | 83) || is_modifier(code)
}

/// Mission 85: what one held physical key is sending (recorded at its press, so its release always undoes exactly
/// that, even if the mapping changed meanwhile).
#[derive(Clone,Copy,Debug,PartialEq)]
struct Press {keys:[u8;4],mouse:u8,symbol:u16,remapped:bool}
impl Press {
    fn repeats(&self)->bool {self.mouse==0&&self.keys.iter().any(|k|*k!=0&&!no_repeat(*k))}
}

pub struct Keyboard {
    held:[Option<Press>;256],
    /// Mission 85: per logical output key (HID code): how many held physical keys send it, and the descriptor its
    /// KeyDown used (its KeyUp must match it).
    out:[u8;256],
    out_key:[Option<KeyDescriptor>;256],
    /// Mission 85: held physical keys sending the left / right mouse button.
    mouse:[u8;2],
    repeat:Option<(u8,Instant)>,
    mods:u16,
    pub external_mods:u16,
    /// Mission 85: per physical key: None = the key itself (default), Some(binding) = what it sends instead (a
    /// binding with no keys and no mouse button = disabled).
    map:[Option<Binding>;256],
    /// Mission 85: where mouse buttons sent by remapped keys click (the game's pointer; set by the caller).
    pub cursor:(f64,f64),
}
impl Default for Keyboard {fn default()->Self {Self{held:[None;256],out:[0;256],out_key:[None;256],mouse:[0;2],repeat:None,mods:0,external_mods:0,map:[None;256],cursor:(0.0,0.0)}}}
impl Keyboard {
    /// Mission 85: the remapping of the USB Keyboard profile (an empty list = every key sends itself). Keys held now
    /// keep what they send until released.
    pub fn set_map(&mut self,overrides:&[(u8,Binding)]) {
        self.map=[None;256];
        for (code,b) in overrides {self.map[*code as usize]=Some(*b);}
    }
    pub fn is_remapped(&self)->bool {self.map.iter().any(Option::is_some)}
    /// The modifier state for new key events: Shift / Ctrl / Alt from the keys this keyboard is SENDING (a remapped or
    /// disabled Shift no longer shifts), Caps Lock / Num Lock / shift lock from the driver, plus other sources'.
    fn mods_now(&self)->u16 {
        let o=|a:usize,b:usize|self.out[a]>0||self.out[b]>0;
        // a remapped Caps Lock still toggles libogc's Caps Lock state (and LED): letters then ignore it
        let locks=if self.map[57].is_some(){NUMLOCK|4}else{CAPS|NUMLOCK|4};
        (if o(225,229){SHIFT&!4}else{0})|(if o(224,228){CTRL}else{0})|(if o(226,230){ALT}else{0})|(self.mods&locks)|self.external_mods
    }
    /// libogc KEYBOARD event types: connected=0, disconnected=1, press=2, release=3.
    pub fn event(&mut self,kind:u32,code:u8,symbol:u16,mods:u16,now:Instant,mut emit:impl FnMut(PlayerEvent)) {
        self.mods=mods;
        if kind==1 {self.release_all(emit);return;}
        if kind==3 {
            if let Some(p)=self.held[code as usize].take(){self.release_press(p,&mut emit);}
            if self.repeat.map(|r|r.0)==Some(code){self.repeat=None;}
        } else if kind==2 && self.held[code as usize].is_none() {
            let p=match self.map[code as usize] {
                Some(b)=>Press{keys:b.keys,mouse:b.mouse,symbol:0,remapped:true},
                None=>{
                    if descriptor(code,symbol,mods|self.external_mods).is_none() {return;}
                    Press{keys:[code,0,0,0],mouse:0,symbol,remapped:false}
                }
            };
            self.held[code as usize]=Some(p);
            self.press(p,&mut emit);
            if p.repeats(){self.repeat=Some((code,now+Duration::from_millis(450)));}
        }
    }
    fn press(&mut self,p:Press,emit:&mut impl FnMut(PlayerEvent)) {
        // Modifiers first, so the keys after them see the new modifier state.
        for modifiers in [true,false] {
            for k in p.keys {
                if k==0||is_modifier(k)!=modifiers {continue;}
                let i=k as usize;
                self.out[i]=self.out[i].saturating_add(1);
                if self.out[i]!=1 {continue;}
                let m=self.mods_now()|if p.remapped&&(83..=99).contains(&k){NUMLOCK}else{0};
                if let Some(key)=descriptor(k,if p.remapped{0}else{p.symbol},m) {
                    self.out_key[i]=Some(key);
                    emit(PlayerEvent::KeyDown{key});
                    if let Some(e)=text_event(key,m){emit(e);}
                }
            }
        }
        for (bit,button) in [(1u8,MouseButton::Left),(2,MouseButton::Right)] {
            if p.mouse&bit!=0 {
                let n=&mut self.mouse[(bit>>1) as usize];
                *n=n.saturating_add(1);
                if *n==1 {emit(PlayerEvent::MouseDown{x:self.cursor.0,y:self.cursor.1,button,index:None});}
            }
        }
    }
    fn release_press(&mut self,p:Press,emit:&mut impl FnMut(PlayerEvent)) {
        // Other keys before modifiers.
        for modifiers in [false,true] {
            for k in p.keys {
                if k==0||is_modifier(k)!=modifiers {continue;}
                let i=k as usize;
                if self.out[i]==0 {continue;}
                self.out[i]-=1;
                if self.out[i]==0 {if let Some(key)=self.out_key[i].take(){emit(PlayerEvent::KeyUp{key});}}
            }
        }
        for (bit,button) in [(1u8,MouseButton::Left),(2,MouseButton::Right)] {
            if p.mouse&bit!=0 {
                let n=&mut self.mouse[(bit>>1) as usize];
                if *n>0 {*n-=1;if *n==0 {emit(PlayerEvent::MouseUp{x:self.cursor.0,y:self.cursor.1,button});}}
            }
        }
    }
    /// At most one repeat per poll; no catch-up burst after a slow Flash update.
    pub fn tick(&mut self,now:Instant,mut emit:impl FnMut(PlayerEvent)) {
        if let Some((code,next))=self.repeat {
            if now>=next {if let Some(p)=self.held[code as usize] {
                for k in p.keys {
                    if k==0||no_repeat(k) {continue;}
                    let m=self.mods_now()|if p.remapped&&(83..=99).contains(&k){NUMLOCK}else{0};
                    let key=descriptor(k,if p.remapped{0}else{p.symbol},m).or(self.out_key[k as usize]);
                    if let Some(key)=key {emit(PlayerEvent::KeyDown{key});if let Some(e)=text_event(key,m){emit(e);}}
                }
                self.repeat=Some((code,now+Duration::from_millis(50)));
            }}
        }
    }
    pub fn release_all(&mut self,mut emit:impl FnMut(PlayerEvent)) {
        for range in [0..224usize,224..256] {
            for i in range {
                self.out[i]=0;
                if let Some(key)=self.out_key[i].take(){emit(PlayerEvent::KeyUp{key});}
            }
        }
        for (i,button) in [MouseButton::Left,MouseButton::Right].into_iter().enumerate() {
            if self.mouse[i]>0 {self.mouse[i]=0;emit(PlayerEvent::MouseUp{x:self.cursor.0,y:self.cursor.1,button});}
        }
        self.held=[None;256];
        self.repeat=None;self.mods=0;self.external_mods=0;
    }
}

/// Wii Remote OSK taps use the identical translator, including editing events.
pub fn tap(code:u8,shift:bool,mut emit:impl FnMut(PlayerEvent)) {
    let mods=if shift {1}else{0};
    let modifier=descriptor(225,0,mods).unwrap();
    if shift {emit(PlayerEvent::KeyDown{key:modifier});}
    if let Some(key)=descriptor(code,0,mods) {emit(PlayerEvent::KeyDown{key});if let Some(e)=text_event(key,mods){emit(e);}emit(PlayerEvent::KeyUp{key});}
    if shift {emit(PlayerEvent::KeyUp{key:modifier});}
}

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn no_duplicate_text_and_disconnect_releases() {
        let mut k=Keyboard::default();let now=Instant::now();let mut v=Vec::new();
        k.event(2,4,97,0,now,|e|v.push(e));k.event(2,4,97,0,now,|e|v.push(e));
        assert_eq!(v.len(),2);assert!(matches!(v[1],PlayerEvent::TextInput{codepoint:'a'}));
        k.event(1,0,0,0,now,|e|v.push(e));assert_eq!(v.len(),3);assert!(matches!(v[2],PlayerEvent::KeyUp{..}));
        k.tick(now+Duration::from_secs(3),|e|v.push(e));assert_eq!(v.len(),3);
    }
    #[test] fn repeat_is_bounded_and_shift_is_not_repeated() {
        let now=Instant::now();let mut k=Keyboard::default();let mut v=Vec::new();
        k.event(2,225,0,SHIFT,now,|e|v.push(e));k.tick(now+Duration::from_secs(5),|e|v.push(e));assert_eq!(v.len(),1);
        k.event(2,4,65,SHIFT,now,|e|v.push(e));k.tick(now+Duration::from_secs(5),|e|v.push(e));assert_eq!(v.len(),5);
        assert!(matches!(v[4],PlayerEvent::TextInput{codepoint:'A'}));
    }
    #[test] fn edits_and_shortcuts_do_not_insert_characters() {
        assert!(matches!(text_event(descriptor(42,0,0).unwrap(),0),Some(PlayerEvent::TextControl{code:TextControlCode::Backspace})));
        assert!(matches!(text_event(descriptor(76,0,0).unwrap(),0),Some(PlayerEvent::TextControl{code:TextControlCode::Delete})));
        assert!(matches!(text_event(descriptor(4,0,CTRL).unwrap(),CTRL),Some(PlayerEvent::TextControl{code:TextControlCode::SelectAll})));
        assert!(text_event(descriptor(5,0,CTRL).unwrap(),CTRL).is_none());
        assert!(text_event(descriptor(43,0,0).unwrap(),0).is_none());
    }
    #[test] fn punctuation_case_and_locations() {
        assert_eq!(descriptor(4,0,CAPS|SHIFT).unwrap().logical_key,LogicalKey::Character('a'));
        assert_eq!(descriptor(30,0,SHIFT).unwrap().logical_key,LogicalKey::Character('!'));
        assert_eq!(descriptor(52,0,SHIFT).unwrap().logical_key,LogicalKey::Character('"'));
        assert_eq!(descriptor(229,0,SHIFT).unwrap().key_location,KeyLocation::Right);
        let mut v=Vec::new();tap(4,true,|e|v.push(e));assert_eq!(v.len(),5);
    }
}

#[cfg(test)]
#[path = "keyboard_m85_tests.rs"]
mod m85_tests;

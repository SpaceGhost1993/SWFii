//! Fixed-size controller snapshots and source-aware Flash event ownership.
//! No VM changes, allocation, filesystem access or callbacks in the polling path.
use crate::keyboard;
use ruffle_core::events::{KeyDescriptor, MouseButton, PlayerEvent};

pub const BUTTONS: [&str; 20] = ["A","B","X","Y","Start/+","Minus","L","R","Z/ZL","ZR","Up","Down","Left","Right","1","2","C","Nunchuk Z","Stick L","Stick R"];
pub const DEVICES: [&str;7] = ["Wii Remote (+Nunchuk)","GameCube port 1","GameCube port 2","GameCube port 3","GameCube port 4","Classic / Classic Pro (Remote 1)","USB keyboard (direct)"];
pub const PRESETS: [&str;5] = ["Point-and-Click","Arrows + Space","WASD + Mouse","Platformer","Custom"];
pub const MODES: [&str;5] = ["Disabled","Arrow keys","WASD","Mouse","Custom keys"];
/// Mission 82: stick mode 4 (stick 0 only, i.e. the Nunchuk / left stick): each direction sends its own binding,
/// `Profile::stick_map` = [Up, Down, Left, Right]. Set by the graphical Nunchuk pop-up only when the four directions
/// are not one of the classic modes (Disabled / Arrow keys / WASD), so other profiles keep their M81 bytes.
pub const STICK_CUSTOM:u8=4;
/// The keys the classic stick modes send, as [Up, Down, Left, Right] (the Mapper's mode 1 and 2 tables).
pub const STICK_ARROWS:[u8;4]=[82,81,80,79];
pub const STICK_WASD:[u8;4]=[26,22,4,7];

/// An action is a chord of up to four USB-HID physical keys plus mouse buttons.
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct Binding { pub keys:[u8;4], pub mouse:u8 }
impl Binding {
    pub const fn key(code:u8)->Self {Self {keys:[code,0,0,0],mouse:0}}
    pub fn label(self)->String {
        let mut v=Vec::new();
        for code in self.keys.into_iter().filter(|c|*c!=0) {v.push(key_name(code));}
        if self.mouse&1!=0 {v.push("MouseLeft".into());} if self.mouse&2!=0 {v.push("MouseRight".into());}
        if v.is_empty(){"Unassigned".into()}else{v.join("+")}
    }
}
pub fn key_name(code:u8)->String {
    if code==0 {return "Unassigned".into();}
    keyboard::descriptor(code,0,0).map(|d|format!("{:?}",d.physical_key)).unwrap_or_else(||format!("HID {code}"))
}
pub fn key_choices()->Vec<Binding> {
    let mut a=vec![Binding::default(),Binding {mouse:1,..Binding::default()},Binding {mouse:2,..Binding::default()}];
    for c in (4..=82).chain(224..=230) {if keyboard::descriptor(c,0,0).is_some(){a.push(Binding::key(c));}}
    a
}

#[derive(Clone,Debug,PartialEq)]
/// Mission 79: `layout` is the controller-list entry this profile belongs to (1..=6, menu::CHOICES order); 0 = a
/// profile from M78 or earlier, which named only the device. Written only when non-zero, so such files stay unchanged.
/// Mission 85: `usb_map` = the USB Keyboard profile's per-key overrides, (physical HID code, what it sends instead),
/// sorted by code, at most one per key. Keys not listed keep their normal behaviour (default passthrough); a binding
/// with no key and no mouse button disables the key. Written as `u<code>=` lines only when not empty, so every other
/// profile encodes byte-identically to M84.
/// Mission 86: `rstick_map` = stick 1's (the Classic Controller Pro's right stick) four directions [Up, Down, Left, Right]
/// while `sticks[1]` is STICK_CUSTOM; written as a4..a7 lines only then, so other profiles encode byte-identically to M85.
pub struct Profile {pub device:u8,pub preset:u8,pub map:[Binding;20],pub sticks:[u8;2],pub deadzone:u8,pub speed:u16,pub layout:u8,pub stick_map:[Binding;4],pub usb_map:Vec<(u8,Binding)>,pub rstick_map:[Binding;4]}
impl Default for Profile {fn default()->Self {let mut p=Self{device:0,preset:0,map:[Binding::default();20],sticks:[0,0],deadzone:25,speed:500,layout:0,stick_map:[Binding::default();4],usb_map:Vec::new(),rstick_map:[Binding::default();4]};p.set_preset(0);p}}
impl Profile {
    pub fn from_legacy(c:&crate::controls::Controls)->Self {
        let mut p=Self::default();
        for (old,new) in [0usize,1,4,5,15,10,11,12,13].into_iter().enumerate() {
            p.map[new]=match c.map[old] {
                crate::controls::Action::None=>Binding::default(),
                crate::controls::Action::MouseLeft=>Binding{mouse:1,..Binding::default()},
                crate::controls::Action::MouseRight=>Binding{mouse:2,..Binding::default()},
                crate::controls::Action::Key(physical,_)=>{
                    (4u8..=99).chain(224..=230).find(|&code|keyboard::descriptor(code,0,0).is_some_and(|k|k.physical_key==physical)).map(Binding::key).unwrap_or_default()
                }
            };
        }p
    }
    pub fn set_preset(&mut self,n:u8) {
        self.preset=n.min(4);if n==4 {return;}
        self.map=[Binding::default();20];self.sticks=[3,0];self.stick_map=[Binding::default();4];self.rstick_map=[Binding::default();4];
        self.map[0].mouse=1;self.map[1].mouse=2;self.map[4]=Binding::key(40);self.map[5]=Binding::key(41);
        for (i,k) in [82,81,80,79].into_iter().enumerate(){self.map[10+i]=Binding::key(k);}
        self.map[15]=Binding::key(44);
        if n!=0 {self.sticks[0]=1;self.map[0]=Binding::key(44);self.map[1]=Binding::key(29);self.map[2]=Binding::key(27);self.map[3]=Binding::key(6);}
        if n==2 {self.sticks=[2,3];for (i,k) in [26,22,4,7].into_iter().enumerate(){self.map[10+i]=Binding::key(k);}self.map[6].mouse=1;self.map[7].mouse=1;self.map[8]=Binding::key(225);self.map[1]=Binding::key(8);self.map[2]=Binding::key(21);}
    }
    /// Mission 82: stick 0's four directions as bindings [Up, Down, Left, Right]; None while it moves the pointer (mode 3).
    pub fn stick_bindings(&self)->Option<[Binding;4]> {
        match self.sticks[0] {0=>Some([Binding::default();4]),1=>Some(STICK_ARROWS.map(Binding::key)),2=>Some(STICK_WASD.map(Binding::key)),STICK_CUSTOM=>Some(self.stick_map),_=>None}
    }
    /// Mission 82: set stick 0's four directions. A classic mode is used whenever it sends exactly these keys.
    pub fn set_stick_bindings(&mut self,b:[Binding;4]) {
        let none=[Binding::default();4];
        self.sticks[0]=if b==none {0} else if b==STICK_ARROWS.map(Binding::key) {1} else if b==STICK_WASD.map(Binding::key) {2} else {STICK_CUSTOM};
        self.stick_map=if self.sticks[0]==STICK_CUSTOM {b} else {none};
    }
    /// Mission 86: any stick's four directions as bindings [Up, Down, Left, Right]; None while it moves the pointer (mode 3).
    pub fn stick_bindings_of(&self,stick:usize)->Option<[Binding;4]> {
        if stick==0 {return self.stick_bindings();}
        match self.sticks[1] {0=>Some([Binding::default();4]),1=>Some(STICK_ARROWS.map(Binding::key)),2=>Some(STICK_WASD.map(Binding::key)),STICK_CUSTOM=>Some(self.rstick_map),_=>None}
    }
    /// Mission 86: set any stick's four directions (a classic mode whenever it sends exactly these keys).
    pub fn set_stick_bindings_of(&mut self,stick:usize,b:[Binding;4]) {
        if stick==0 {return self.set_stick_bindings(b);}
        let none=[Binding::default();4];
        self.sticks[1]=if b==none {0} else if b==STICK_ARROWS.map(Binding::key) {1} else if b==STICK_WASD.map(Binding::key) {2} else {STICK_CUSTOM};
        self.rstick_map=if self.sticks[1]==STICK_CUSTOM {b} else {none};
    }
    /// Mission 86: the stick moves the pointer (stick mode 3, "Mouse"); its custom directions are cleared.
    pub fn set_stick_pointer(&mut self,stick:usize) {
        self.sticks[stick.min(1)]=3;
        if stick==0 {self.stick_map=[Binding::default();4];} else {self.rstick_map=[Binding::default();4];}
    }
    /// Mission 85: the override of one physical USB key (None: default passthrough).
    pub fn usb_override(&self,code:u8)->Option<Binding> {self.usb_map.iter().find(|(c,_)|*c==code).map(|(_,b)|*b)}
    /// Mission 85: set (Some) or remove (None: back to the key's normal behaviour) one physical key's override. An
    /// override that sends exactly the key itself is the default and is not stored.
    pub fn set_usb_override(&mut self,code:u8,b:Option<Binding>) {
        self.usb_map.retain(|(c,_)|*c!=code);
        if let Some(b)=b.filter(|b|*b!=Binding::key(code)) {self.usb_map.push((code,b));self.usb_map.sort_by_key(|(c,_)|*c);}
    }
    pub fn encode(&self)->String {
        let mut s=format!("WiiFlashControls 1\ndevice={}\npreset={}\nsticks={},{}\ndeadzone={}\nspeed={}\n",self.device,self.preset,self.sticks[0],self.sticks[1],self.deadzone,self.speed);
        for (i,b) in self.map.iter().enumerate(){s+=&format!("b{}={},{},{},{},{}\n",i,b.keys[0],b.keys[1],b.keys[2],b.keys[3],b.mouse);}
        if self.sticks[0]==STICK_CUSTOM {for (i,b) in self.stick_map.iter().enumerate(){s+=&format!("a{}={},{},{},{},{}\n",i,b.keys[0],b.keys[1],b.keys[2],b.keys[3],b.mouse);}}
        if self.sticks[1]==STICK_CUSTOM {for (i,b) in self.rstick_map.iter().enumerate(){s+=&format!("a{}={},{},{},{},{}\n",i+4,b.keys[0],b.keys[1],b.keys[2],b.keys[3],b.mouse);}}
        for (c,b) in &self.usb_map {s+=&format!("u{}={},{},{},{},{}\n",c,b.keys[0],b.keys[1],b.keys[2],b.keys[3],b.mouse);}
        if self.layout!=0 {s+=&format!("layout={}\n",self.layout);}
        s
    }
    /// Strict and bounded: damaged or newer profiles fall back in the caller.
    pub fn decode(s:&str)->Option<Self> {
        if s.len()>8192 {return None;}let mut lines=s.lines();if lines.next()? != "WiiFlashControls 1" {return None;}
        let mut p=Self::default();let mut seen=0u32;let mut seen_a=0u32;
        let binding=|n:&[u16]|->Option<Binding>{if n[4]>3{return None;}let mut keys=[0;4];for (dst,src) in keys.iter_mut().zip(&n[..4]) {if *src>255||(*src!=0&&keyboard::descriptor(*src as u8,0,0).is_none()){return None;}*dst=*src as u8;}Some(Binding{keys,mouse:n[4] as u8})};
        for l in lines {let (k,v)=l.split_once('=')?;let nums:Vec<u16>=v.split(',').map(str::parse).collect::<Result<_,_>>().ok()?;
            match (k,nums.as_slice()) {
                ("device",[n]) if *n<7=>{p.device=*n as u8;seen|=1;},("preset",[n]) if *n<5=>{p.preset=*n as u8;seen|=2;},
                ("sticks",[a,b]) if *a<5&&*b<5=>{p.sticks=[*a as u8,*b as u8];seen|=4;},
                ("deadzone",[n]) if (10..=70).contains(n)=>{p.deadzone=*n as u8;seen|=8;},("speed",[n]) if (100..=2000).contains(n)=>{p.speed=*n;seen|=16;},
                ("layout",[n]) if *n<=6=>p.layout=*n as u8,
                // Mission 85: one USB key override per line; the key must be on SWFii's keyboard (usb_keys), at most once.
                (_, n@[_,_,_,_,_]) if k.starts_with('u')=>{let code:u8=k[1..].parse().ok()?;if crate::usb_keys::find(code).is_none()||p.usb_map.iter().any(|(c,_)|*c==code){return None;}let b=binding(n)?;if b==Binding::key(code){return None;}p.usb_map.push((code,b));},
                (_, n@[_,_,_,_,_]) if k.starts_with('a')=>{let i:usize=k[1..].parse().ok()?;if i>=8||seen_a&(1<<i)!=0{return None;}let b=binding(n)?;if i<4 {p.stick_map[i]=b;} else {p.rstick_map[i-4]=b;}seen_a|=1<<i;},
                (_, [a,b,c,d,m]) if k.starts_with('b')=>{let i:usize=k[1..].parse().ok()?;if i>=20||*m>3{return None;}let mut keys=[0;4];for (dst,src) in keys.iter_mut().zip([a,b,c,d]) {if *src>255||(*src!=0&&keyboard::descriptor(*src as u8,0,0).is_none()){return None;}*dst=*src as u8;}p.map[i]=Binding{keys,mouse:*m as u8};seen|=1<<(i+5);},
                _=>return None,
            }
        }
        p.usb_map.sort_by_key(|(c,_)|*c);
        // Mission 82: the four a-lines come exactly with stick mode 4, never otherwise. Mission 86: a0..a3 = stick 0,
        // a4..a7 = stick 1, each group exactly with its stick in mode 4.
        let want_a=(if p.sticks[0]==STICK_CUSTOM {0xf} else {0})|(if p.sticks[1]==STICK_CUSTOM {0xf0} else {0});
        (seen==0x1ffffff&&seen_a==want_a).then_some(p)
    }
}

#[derive(Clone,Copy,Debug,Default)]
pub struct Snapshot {pub connected:bool,pub held:u32,pub axes:[f32;4]}
pub struct Mapper {old:[Option<KeyDescriptor>;256],mouse:u8,axes:[i8;4],pub cursor:(f64,f64),pub virtual_pointer:bool,seen_pointer:bool,pub external_mods:u16,blocked:u32,block_axes:[bool;4],pub remote_mouse:bool,remote_held:u32,remote_blocked:u32,remote_q:bool,last_click:Option<(f64,f64,f64,usize)>}
impl Default for Mapper {fn default()->Self{Self{old:[None;256],mouse:0,axes:[0;4],cursor:(320.0,240.0),virtual_pointer:false,seen_pointer:false,external_mods:0,blocked:0,block_axes:[false;4],remote_mouse:false,remote_held:0,remote_blocked:0,remote_q:false,last_click:None}}}
impl Mapper {
    /// Call on menu/profile transitions. A held button or displaced stick must
    /// return to rest before it can affect Flash again.
    pub fn quarantine(&mut self,s:Snapshot) {self.blocked=s.held;self.block_axes=[true;4];self.axes=[0;4];self.remote_q=true;}
    /// Mission 117 (K2): with the USB keyboard profile, Wii Remote 1 is the mouse: its pointer moves the Flash pointer
    /// (as before) and, while `remote_mouse` is set, its A / B buttons (BUTTONS bits 0 / 1) are the left / right mouse
    /// buttons. `held`: Wii Remote 1's buttons this loop. Buttons held when the mapper is quarantined (leaving a menu)
    /// count only after they were released, like the selected controller's own buttons.
    pub fn set_remote(&mut self,held:u32) {self.remote_held=held;}
    /// Mission 80: take these buttons away from Flash until they are released (keys they hold are released on the
    /// next update). Used for the diagnostics chord, so its buttons never act in the game while it is recognised.
    pub fn block(&mut self,bits:u32) {self.blocked|=bits;self.remote_blocked|=bits&3;} // M134: also Wii Remote A/B as mouse (USB keyboard profile)
    /// Mission 89: Player 2's mapper uses Player 1's pointer (Flash has one mouse pointer): same position, and its mouse
    /// buttons work only once Player 1's pointer has been seen (exactly as Player 1's own buttons).
    pub fn follow(&mut self,other:&Mapper) {self.cursor=other.cursor;self.seen_pointer=other.seen_pointer;}
    /// Mission 22: releasing buttons must not move the pointer, so the bounds are never smaller than where it already is
    /// (a 16:9 viewport is 854 wide, and a fixed 640 here pulled the pointer left on every pause).
    pub fn release(&mut self,emit:impl FnMut(PlayerEvent)){let bounds=((self.cursor.0+1.0).max(640.0),(self.cursor.1+1.0).max(480.0));let rm=self.remote_mouse;self.remote_mouse=false;self.update(&Profile::default(),Snapshot::default(),None,0.0,0.0,bounds,emit);self.remote_mouse=rm;self.remote_q=true;}
    pub fn update(&mut self,p:&Profile,s:Snapshot,ir:Option<(f64,f64)>,dt:f64,clock:f64,bounds:(f64,f64),mut emit:impl FnMut(PlayerEvent)) {
        self.blocked &= s.held;let held=if s.connected {s.held & !self.blocked}else{0};let mut keys=[false;256];let mut mouse=0u8;
        let previous_cursor=self.cursor;let previous_seen=self.seen_pointer;
        if s.connected {
            for (i,b) in p.map.iter().enumerate(){if held&(1<<i)!=0 {for k in b.keys {keys[k as usize]=k!=0;}mouse|=b.mouse;}}
            for stick in 0..2 {let mode=p.sticks[stick];for axis in 0..2 {let i=stick*2+axis;let v=if s.axes[i].is_finite(){s.axes[i].clamp(-1.0,1.0)}else{0.0};let dz=p.deadzone as f32/100.0;
                if self.block_axes[i]&&v.abs()<dz {self.block_axes[i]=false;}
                if self.block_axes[i] {continue;}
                let threshold=if self.axes[i]!=0 {dz*0.75}else{dz};let dir=if v>threshold {1}else if v< -threshold {-1}else{0};self.axes[i]=dir;
                if mode==STICK_CUSTOM&&dir!=0 {let b=(if stick==0 {&p.stick_map} else {&p.rstick_map})[match(axis,dir){(0,-1)=>2,(0,_)=>3,(1,-1)=>1,_=>0}];for k in b.keys {keys[k as usize]|=k!=0;}mouse|=b.mouse;}
                if (mode==1||mode==2)&&dir!=0 {let code=match(mode,axis,dir){(1,0,-1)=>80,(1,0,_)=>79,(1,1,-1)=>81,(1,1,_)=>82,(2,0,-1)=>4,(2,0,_)=>7,(2,1,-1)=>22,_=>26};keys[code]=true;}
                if mode==3&&v.abs()>dz {let speed=(v.abs()-dz)/(1.0-dz)*v.signum();let delta=speed as f64*p.speed as f64*dt.clamp(0.0,0.1);if axis==0 {self.cursor.0+=delta;}else{self.cursor.1-=delta;}}
            }}
        }else{self.axes=[0;4];}
        if self.virtual_pointer&&s.connected {self.seen_pointer=true;}
        if let Some((x,y))=ir.filter(|(x,y)|x.is_finite()&&y.is_finite()){self.cursor=(x,y);self.seen_pointer=true;}
        if self.remote_mouse {
            if self.remote_q {self.remote_blocked=self.remote_held;self.remote_q=false;}
            self.remote_blocked&=self.remote_held;
            let r=self.remote_held&!self.remote_blocked;
            if r&1!=0 {mouse|=1;}
            if r&2!=0 {mouse|=2;}
        }
        if !self.seen_pointer {mouse=0;}
        self.cursor.0=self.cursor.0.clamp(0.0,bounds.0.max(1.0)-1.0);self.cursor.1=self.cursor.1.clamp(0.0,bounds.1.max(1.0)-1.0);
        if previous_cursor!=self.cursor||(!previous_seen&&self.seen_pointer) {emit(PlayerEvent::MouseMove{x:self.cursor.0,y:self.cursor.1});}
        let mods=self.external_mods | if keys[225]||keys[229]{keyboard::SHIFT}else{0} | if keys[224]||keys[228]{keyboard::CTRL}else{0} | if keys[226]||keys[230]{keyboard::ALT}else{0};
        // Release ordinary keys before modifiers; press modifiers before keys.
        for range in [0..224,224..256] {for k in range {if self.old[k].is_some()&&!keys[k] {let key=self.old[k].take().unwrap();emit(PlayerEvent::KeyUp{key});}}}
        for range in [224..256,0..224] {for k in range {if keys[k]&&self.old[k].is_none() {if let Some(key)=keyboard::descriptor(k as u8,0,mods){self.old[k]=Some(key);emit(PlayerEvent::KeyDown{key});if let Some(e)=keyboard::text_event(key,mods){emit(e);}}}}}
        let(x,y)=self.cursor;
        for (bit,button) in [(1,MouseButton::Left),(2,MouseButton::Right)] {if (self.mouse^mouse)&bit!=0 {if mouse&bit!=0 {let index=if bit==1 {let n=self.last_click.filter(|(t,a,b,_)|clock-*t<0.5&&(x-*a).powi(2)+(y-*b).powi(2)<144.0).map_or(0,|(_,_,_,n)|n.saturating_add(1));self.last_click=Some((clock,x,y,n));Some(n)}else{None};emit(PlayerEvent::MouseDown{x,y,button,index});}else{emit(PlayerEvent::MouseUp{x,y,button});}}}self.mouse=mouse;
    }
}

/// Mission 80: Wii Remote 1 + 2 + D-pad Down (physical buttons, gamepad::BUTTONS bits 14, 15 and 11) toggled the
/// live diagnostics overlay. Mission 134 (A1): B (bit 1) is required too, so the overlay no longer opens by accident in
/// games that use 1, 2 and Down together: 1 + 2 + D-pad Down + B. Any part of the combination is ordinary gameplay input.
pub const DIAG_CHORD:u32=(1<<14)|(1<<15)|(1<<11)|(1<<1);
/// Edge detector for DIAG_CHORD: fires once when all four are held, then not again until all four were let go
/// (holding does not repeat; pressing the combination again toggles back).
#[derive(Default,Debug)]
pub struct Chord {latched:bool}
impl Chord {
    /// `held`: the Wii Remote's raw buttons (upright bit layout, independent of the gameplay mappings).
    pub fn update(&mut self,connected:bool,held:u32)->bool {
        let held=if connected {held}else{0};
        let fire=held&DIAG_CHORD==DIAG_CHORD&&!self.latched;
        if fire {self.latched=true;}
        if held&DIAG_CHORD==0 {self.latched=false;}
        fire
    }
    pub fn latched(&self)->bool {self.latched}
}

/// USB stays a keyboard; this arbiter only prevents another input source from
/// releasing its held keys. Repeats within one source remain intact.
/// Mission 85: mouse buttons too: a remapped USB key and a Wii Remote button pressing the same mouse button give one
/// MouseDown (the first) and one MouseUp (the last release).
pub struct EventMux {owners:[u8;256],suppress_text:[bool;3],mouse_owners:[u8;3],m106_down_loop:Vec<u32>,m150_up_loop:Vec<u32>}
impl Default for EventMux {fn default()->Self{Self{owners:[0;256],suppress_text:[false;3],mouse_owners:[0;3],m106_down_loop:vec![0;256],m150_up_loop:vec![0;256]}}}
/// Mission 106 (O4): key events the mux delivered to the player: downs, ups, ups delivered in the same main loop as the
/// key's down (the press began and ended between two Flash updates, so no update saw the key held), and the loop count.
pub mod m106k {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    pub static DOWNS: AtomicU32 = AtomicU32::new(0);
    pub static UPS: AtomicU32 = AtomicU32::new(0);
    pub static SAME_LOOP_UPS: AtomicU32 = AtomicU32::new(0);
    /// main-loop number (1, 2, ...); the host calls `next_loop` once per loop, before polling input
    pub static LOOP: AtomicU32 = AtomicU32::new(1);
    /// Mission 150 (F, diagnostics only): a key pressed again at most 3 main loops after its release (a fighting game can
    /// read that as a double tap / dash); of them arrow keys; the event itself is unchanged.
    pub static M150_REPRESS: AtomicU32 = AtomicU32::new(0);
    pub static M150_REPRESS_ARROWS: AtomicU32 = AtomicU32::new(0);
    pub fn next_loop() { LOOP.fetch_add(1, Relaxed); }
    pub fn take() -> [u32; 3] { M150_REPRESS.store(0, Relaxed); M150_REPRESS_ARROWS.store(0, Relaxed); [DOWNS.swap(0, Relaxed), UPS.swap(0, Relaxed), SAME_LOOP_UPS.swap(0, Relaxed)] }
}
impl EventMux {
    /// Mission 106 (O4): keys the player currently sees held (delivered down, no up yet).
    pub fn m106_held(&self)->u32 {self.owners.iter().filter(|o|**o!=0).count() as u32}
    pub fn modifiers_except(&self,source:u8)->u16 {
        use ruffle_core::events::PhysicalKey as P;
        let held=|p:P|self.owners[p as usize]&!(1<<source)!=0;
        (if held(P::ShiftLeft)||held(P::ShiftRight){keyboard::SHIFT}else{0}) |
        (if held(P::ControlLeft)||held(P::ControlRight){keyboard::CTRL}else{0}) |
        (if held(P::AltLeft)||held(P::AltRight){keyboard::ALT}else{0})
    }

    pub fn event(&mut self,source:u8,e:PlayerEvent,mut emit:impl FnMut(PlayerEvent)) {
        if source>=3{return;}
        if self.suppress_text[source as usize]&&matches!(&e,PlayerEvent::TextInput{..}|PlayerEvent::TextControl{..}){return;}
        let mouse=match &e {PlayerEvent::MouseDown{button,..}|PlayerEvent::MouseUp{button,..}=>Some(match button {MouseButton::Left=>0usize,MouseButton::Right=>1,_=>2}),_=>None};
        if let Some(i)=mouse {let bit=1<<source;let old=self.mouse_owners[i];match &e {
            PlayerEvent::MouseDown{..}=>{self.mouse_owners[i]|=bit;if old!=0{return;}},
            _=>{self.mouse_owners[i]&=!bit;if old&bit==0||self.mouse_owners[i]!=0{return;}},
        }}
        let key=match &e {PlayerEvent::KeyDown{key}|PlayerEvent::KeyUp{key}=>Some(key.physical_key),_=>None};
        if let Some(k)=key {let i=k as usize;if i<256 {let bit=1<<source;let old=self.owners[i];match &e {
            PlayerEvent::KeyDown{..}=>{self.suppress_text[source as usize]=old!=0&&old&bit==0;self.owners[i]|=bit;if self.suppress_text[source as usize]{return;}},
            PlayerEvent::KeyUp{..}=>{self.suppress_text[source as usize]=false;self.owners[i]&=!bit;if old&bit==0||self.owners[i]!=0{return;}},_=>{},
        }
        // Mission 106 (O4): delivery counters (the event itself is unchanged)
        {use std::sync::atomic::Ordering::Relaxed;let l=m106k::LOOP.load(Relaxed);match &e {
            PlayerEvent::KeyDown{..}=>{m106k::DOWNS.fetch_add(1,Relaxed);self.m106_down_loop[i]=l;
                let u=self.m150_up_loop[i];if u!=0&&l.wrapping_sub(u)<=3{m106k::M150_REPRESS.fetch_add(1,Relaxed);
                    if matches!(k,ruffle_core::events::PhysicalKey::ArrowLeft|ruffle_core::events::PhysicalKey::ArrowRight|ruffle_core::events::PhysicalKey::ArrowUp|ruffle_core::events::PhysicalKey::ArrowDown){m106k::M150_REPRESS_ARROWS.fetch_add(1,Relaxed);}}},
            PlayerEvent::KeyUp{..}=>{m106k::UPS.fetch_add(1,Relaxed);self.m150_up_loop[i]=l;if self.m106_down_loop[i]==l{m106k::SAME_LOOP_UPS.fetch_add(1,Relaxed);}},_=>{},
        }}}}
        emit(e);
    }
}

pub fn load_profile(path:&std::path::Path)->Option<Profile> {
    use std::io::Read;
    let read=|p:&std::path::Path|{let mut s=String::new();std::fs::File::open(p).ok()?.take(8193).read_to_string(&mut s).ok()?;Profile::decode(&s)};
    read(path).or_else(||read(&path.with_extension("bak")))
}
pub fn save_profile(path:&std::path::Path,p:&Profile)->std::io::Result<()> {
    use std::io::Write;
    if Profile::decode(&p.encode()).is_none(){return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput,"Invalid controls"));}
    std::fs::create_dir_all(path.parent().ok_or_else(||std::io::Error::new(std::io::ErrorKind::InvalidInput,"Missing directory"))?)?;
    let tmp=path.with_extension("tmp");let bak=path.with_extension("bak");
    {let mut f=std::fs::File::create(&tmp)?;f.write_all(p.encode().as_bytes())?;f.flush()?;
        // Match SharedObject storage: libfat/newlib may not implement fsync.
        // Keep a previous version; do not promise power-loss atomicity.
        let _=f.sync_all();}
    if path.exists(){if bak.exists(){std::fs::remove_file(&bak)?;}std::fs::rename(path,&bak)?;}
    if let Err(e)=std::fs::rename(&tmp,path){if bak.exists(){let _=std::fs::rename(&bak,path);}return Err(e);}Ok(())
}

#[cfg(test)] #[path="gamepad_m86_tests.rs"] mod m86_tests;
#[cfg(test)] #[path="gamepad_m87_tests.rs"] mod m87_tests;
#[cfg(test)] mod m106_input_tests {
    use super::*;
    /// Mission 150 (F): a release followed by a press of the same key within 3 loops is counted (arrows separately);
    /// a press 5 loops after the release is not; the events pass unchanged.
    #[test] fn m150_repress_counter(){
        use std::sync::atomic::Ordering::Relaxed;
        let mut m=EventMux::default();let left=keyboard::descriptor(80,0,0).unwrap();let mut v=vec![];
        let (r0,a0)=(m106k::M150_REPRESS.load(Relaxed),m106k::M150_REPRESS_ARROWS.load(Relaxed));
        m106k::next_loop();m.event(1,PlayerEvent::KeyDown{key:left},|e|v.push(e));
        m106k::next_loop();m.event(1,PlayerEvent::KeyUp{key:left},|e|v.push(e));
        m106k::next_loop();m106k::next_loop();m.event(1,PlayerEvent::KeyDown{key:left},|e|v.push(e));
        assert!(m106k::M150_REPRESS.load(Relaxed)>r0&&m106k::M150_REPRESS_ARROWS.load(Relaxed)>a0,"re-press after 2 loops counted");
        let (r1,_)=(m106k::M150_REPRESS.load(Relaxed),0);
        m.event(1,PlayerEvent::KeyUp{key:left},|e|v.push(e));
        for _ in 0..5{m106k::next_loop();}
        m.event(1,PlayerEvent::KeyDown{key:left},|e|v.push(e));
        assert_eq!(m106k::M150_REPRESS.load(Relaxed),r1,"press 5 loops later not counted");
        assert_eq!(v.len(),5);
    }
    /// Mission 106 (O4): several key events in one loop reach the player in order, none lost or merged; a press and
    /// release in the same loop is counted; nothing stays held.
    #[test] fn m106_several_events_in_one_loop_keep_order_and_count(){
        use std::sync::atomic::Ordering::Relaxed;
        let mut m=EventMux::default();
        let a=keyboard::descriptor(4,0,0).unwrap();let b=keyboard::descriptor(5,0,0).unwrap();
        let (u0,s0)=(m106k::UPS.load(Relaxed),m106k::SAME_LOOP_UPS.load(Relaxed));
        m106k::next_loop();
        let mut v=vec![];
        for e in [PlayerEvent::KeyDown{key:a},PlayerEvent::KeyDown{key:b},PlayerEvent::KeyUp{key:a},PlayerEvent::KeyDown{key:a},PlayerEvent::KeyUp{key:b}] {m.event(1,e,|e|v.push(e));}
        assert_eq!(v.len(),5);
        let k=|e:&PlayerEvent|match e{PlayerEvent::KeyDown{key}=>(true,key.physical_key),PlayerEvent::KeyUp{key}=>(false,key.physical_key),_=>unreachable!()};
        assert_eq!(v.iter().map(k).collect::<Vec<_>>(),vec![(true,a.physical_key),(true,b.physical_key),(false,a.physical_key),(true,a.physical_key),(false,b.physical_key)]);
        assert_eq!(m.m106_held(),1,"a is held again");
        m106k::next_loop();
        m.event(1,PlayerEvent::KeyUp{key:a},|e|v.push(e));
        assert_eq!(m.m106_held(),0);
        assert!(m106k::UPS.load(Relaxed)>=u0+3);
        assert!(m106k::SAME_LOOP_UPS.load(Relaxed)>=s0+2,"two ups in the loop of their down");
    }
}
#[cfg(test)] mod tests {
    #[test] fn wide_viewport_pointer_reaches_the_right_edge_and_survives_release(){
        let p=Profile::default();let mut m=Mapper::default();let mut moves=Vec::new();
        m.update(&p,Snapshot::default(),Some((800.0,100.0)),0.016,0.0,(854.0,480.0),|e|if let PlayerEvent::MouseMove{x,y}=e{moves.push((x,y));});
        assert_eq!(m.cursor,(800.0,100.0));assert_eq!(moves,vec![(800.0,100.0)]);
        moves.clear();m.release(|e|if let PlayerEvent::MouseMove{x,y}=e{moves.push((x,y));});
        assert_eq!(m.cursor,(800.0,100.0));assert!(moves.is_empty());
        m.update(&p,Snapshot::default(),Some((2000.0,900.0)),0.016,0.0,(854.0,480.0),|_|{});
        assert_eq!(m.cursor,(853.0,479.0));
        let mut small=Mapper::default();small.update(&p,Snapshot::default(),Some((2000.0,900.0)),0.016,0.0,(640.0,480.0),|_|{});
        assert_eq!(small.cursor,(639.0,479.0));small.release(|_|{});assert_eq!(small.cursor,(639.0,479.0));
    }
    use super::*;
    fn snapshot(held:u32)->Snapshot{Snapshot{connected:true,held,..Snapshot::default()}}
    fn feed(m:&mut Mapper,p:&Profile,s:Snapshot)->Vec<PlayerEvent>{let mut v=vec![];m.update(p,s,None,1.0/60.0,1.0,(640.0,480.0),|e|v.push(e));v}
    #[test] fn duplicate_bindings_release_only_last_owner(){let mut p=Profile::default();p.map[0]=Binding::key(44);p.map[1]=Binding::key(44);let mut m=Mapper::default();assert_eq!(feed(&mut m,&p,snapshot(3)).iter().filter(|e|matches!(e,PlayerEvent::KeyDown{..})).count(),1);assert!(!feed(&mut m,&p,snapshot(2)).iter().any(|e|matches!(e,PlayerEvent::KeyUp{..})));assert!(feed(&mut m,&p,Snapshot::default()).iter().any(|e|matches!(e,PlayerEvent::KeyUp{..})));}
    #[test] fn diagonals_hysteresis_and_menu_quarantine(){let mut p=Profile::default();p.sticks=[1,0];let mut m=Mapper::default();let mut s=snapshot(0);s.axes=[0.5,0.5,0.0,0.0];assert_eq!(feed(&mut m,&p,s).iter().filter(|e|matches!(e,PlayerEvent::KeyDown{..})).count(),2);s.axes[0]=0.22;assert!(!feed(&mut m,&p,s).iter().any(|e|matches!(e,PlayerEvent::KeyUp{..})));m.release(|_|{});m.quarantine(s);assert!(!feed(&mut m,&p,s).iter().any(|e|matches!(e,PlayerEvent::KeyDown{..})));feed(&mut m,&p,snapshot(0));assert_eq!(feed(&mut m,&p,s).iter().filter(|e|matches!(e,PlayerEvent::KeyDown{..})).count(),1);}
    #[test] fn chords_modifier_order_mouse_release(){let mut p=Profile::default();p.map[0]=Binding{keys:[4,225,224,0],mouse:1};let mut m=Mapper::default();m.virtual_pointer=true;let v=feed(&mut m,&p,snapshot(1));let ks:Vec<_>=v.iter().filter_map(|e|if let PlayerEvent::KeyDown{key}=e{Some(key.physical_key)}else{None}).collect();assert_eq!(ks[2],ruffle_core::events::PhysicalKey::KeyA);let v=feed(&mut m,&p,Snapshot::default());assert_eq!(v.iter().filter(|e|matches!(e,PlayerEvent::KeyUp{..})).count(),3);assert!(v.iter().any(|e|matches!(e,PlayerEvent::MouseUp{..})));}
    #[test] fn profiles_are_strict_roundtrip(){let mut p=Profile::default();p.set_preset(2);p.map[3].keys=[224,225,4,0];assert_eq!(Profile::decode(&p.encode()),Some(p));assert!(Profile::decode("WiiFlashControls 99").is_none());assert!(Profile::decode(&Profile::default().encode().replace("deadzone=25","deadzone=0")).is_none());assert!(Profile::decode("WiiFlashControls 1\n").is_none());}
    #[test] fn usb_and_gamepad_share_key_without_premature_release(){let mut m=EventMux::default();let key=keyboard::descriptor(4,0,0).unwrap();let mut v=vec![];for (s,e) in [(0,PlayerEvent::KeyDown{key}),(1,PlayerEvent::KeyDown{key}),(0,PlayerEvent::KeyUp{key}),(1,PlayerEvent::KeyUp{key})]{m.event(s,e,|e|v.push(e));}assert_eq!(v.len(),2);assert!(matches!(v[1],PlayerEvent::KeyUp{..}));}
    #[test] fn mouse_bounds_nan_and_disconnect(){let mut p=Profile::default();p.sticks=[3,3];let mut m=Mapper::default();m.virtual_pointer=true;m.cursor=(639.0,0.0);let s=Snapshot{connected:true,held:1,axes:[1.0,1.0,f32::NAN,0.0]};feed(&mut m,&p,s);assert!(m.cursor.0<=639.0&&m.cursor.1>=0.0);let v=feed(&mut m,&p,Snapshot::default());assert_eq!(v.iter().filter(|e|matches!(e,PlayerEvent::MouseUp{..})).count(),1);}
    #[test] fn persistent_profile_backup_and_corrupt_recovery(){
        let dir=std::env::temp_dir().join(format!("wiiflash-m15-{}",std::process::id()));let path=dir.join("game.txt");
        let mut p=Profile::default();save_profile(&path,&p).unwrap();assert_eq!(load_profile(&path),Some(p.clone()));
        p.set_preset(3);save_profile(&path,&p).unwrap();assert_eq!(load_profile(&path),Some(p));
        std::fs::write(&path,"damaged").unwrap();assert_eq!(load_profile(&path),Some(Profile::default()));
        for p in [path.clone(),path.with_extension("bak")] {std::fs::remove_file(p).unwrap();}std::fs::remove_dir(dir).unwrap();
    }
    #[test] fn descriptor_and_modifier_ownership(){
        for code in (4u8..=99).chain(224..=230){if let Some(k)=keyboard::descriptor(code,0,0){assert!((k.physical_key as usize)<256);}}
        let mut mux=EventMux::default();let shift=keyboard::descriptor(225,0,0).unwrap();mux.event(1,PlayerEvent::KeyDown{key:shift},|_|{});
        let mut m=Mapper::default();m.external_mods=mux.modifiers_except(0);let mut p=Profile::default();p.map[0]=Binding::key(4);
        let v=feed(&mut m,&p,snapshot(1));assert!(v.iter().any(|e|matches!(e,PlayerEvent::TextInput{codepoint:'A'})));
        let v=feed(&mut m,&p,snapshot(0));assert!(v.iter().any(|e|matches!(e,PlayerEvent::KeyUp{key} if key.logical_key==ruffle_core::events::LogicalKey::Character('A'))));
    }
    #[test] fn duplicate_source_text_is_suppressed(){
        let mut mux=EventMux::default();let key=keyboard::descriptor(4,0,0).unwrap();let mut v=vec![];
        mux.event(0,PlayerEvent::KeyDown{key},|e|v.push(e));mux.event(0,PlayerEvent::TextInput{codepoint:'a'},|e|v.push(e));
        mux.event(1,PlayerEvent::KeyDown{key},|e|v.push(e));mux.event(1,PlayerEvent::TextInput{codepoint:'a'},|e|v.push(e));
        assert_eq!(v.len(),2);
    }
    #[test] fn diagnostics_chord_toggles_once_and_buttons_1_and_2_stay_gameplay_buttons(){
        // Horizontal defaults: 1 = Z (29), 2 = Space (44), physical Down = Right Arrow (79).
        let mut p=Profile::default();p.map[14]=Binding::key(29);p.map[15]=Binding::key(44);p.map[11]=Binding::key(79);
        let (one,two,down,b)=(1u32<<14,1u32<<15,1u32<<11,1u32<<1);
        let keys_down=|v:&[PlayerEvent]|v.iter().filter_map(|e|if let PlayerEvent::KeyDown{key}=e{Some(key.physical_key)}else{None}).collect::<Vec<_>>();
        let mut m=Mapper::default();let mut c=Chord::default();
        // 1 alone and 2 alone reach the game and never toggle diagnostics.
        assert!(!c.update(true,one));assert_eq!(keys_down(&feed(&mut m,&p,snapshot(one))),vec![ruffle_core::events::PhysicalKey::KeyZ]);
        assert!(!c.update(true,0));feed(&mut m,&p,snapshot(0));
        assert!(!c.update(true,two));assert_eq!(keys_down(&feed(&mut m,&p,snapshot(two))),vec![ruffle_core::events::PhysicalKey::Space]);
        assert!(!c.update(true,0));feed(&mut m,&p,snapshot(0));
        // Mission 134: 1 + 2 + Down without B is gameplay input (the old chord no longer toggles).
        assert!(!c.update(true,one|two|down));assert_eq!(feed(&mut m,&p,snapshot(one|two|down)).iter().filter(|e|matches!(e,PlayerEvent::KeyDown{..})).count(),3);
        assert!(!c.update(true,0));feed(&mut m,&p,snapshot(0));
        // Sequential press 1, then 2, then Down, then B: fires exactly when the fourth button arrives.
        let mut toggles=0;let mut ups=0;let mut downs_after=0;
        for (frame,held) in [one,one|two,one|two|down,one|two|down|b,one|two|down|b,one|two|down|b,two|down,down,0].into_iter().enumerate() {
            if c.update(true,held) {toggles+=1;m.block(DIAG_CHORD);}
            let v=feed(&mut m,&p,snapshot(held));
            ups+=v.iter().filter(|e|matches!(e,PlayerEvent::KeyUp{..})).count();
            if frame>=3 {downs_after+=v.iter().filter(|e|matches!(e,PlayerEvent::KeyDown{..})).count();}
        }
        assert_eq!(toggles,1,"holding the chord toggles once");
        assert_eq!(downs_after,0,"recognised chord input never reaches the game");
        assert_eq!(ups,3,"Z, Space and Right pressed before the chord completed are released");
        // Repeating the combination toggles again (off); disconnecting never fires.
        assert!(c.update(true,one|two|down|b));assert!(!c.update(true,one|two|down|b));c.update(true,0);
        assert!(!c.update(false,one|two|down|b));
        // Letting go of only B and pressing it again (1 + 2 + Down still held) does not re-open: all four must be released.
        assert!(c.update(true,one|two|down|b));assert!(!c.update(true,one|two|down));assert!(!c.update(true,one|two|down|b));c.update(true,0);
        // After release, 1 and 2 work in the game again.
        let mut m2=Mapper::default();m2.block(DIAG_CHORD);feed(&mut m2,&p,snapshot(0));
        assert_eq!(keys_down(&feed(&mut m2,&p,snapshot(one))),vec![ruffle_core::events::PhysicalKey::KeyZ]);
    }
    #[test] fn legacy_mapping_import_and_preset_coverage(){let mut c=crate::controls::Controls::default();c.apply("TWO=q\nA=Shift","test");let p=Profile::from_legacy(&c);assert_eq!(p.map[15],Binding::key(20));assert_eq!(p.map[0],Binding::key(225));for n in 0..5{let mut p=Profile::default();p.set_preset(n);assert_eq!(Profile::decode(&p.encode()),Some(p));}}
}
/// Mission 117 (K2/K4): USB keyboard profile + Wii Remote 1 as the mouse.
#[cfg(test)] mod m117_kbd_pointer_tests {
    use super::*;
    fn step(m:&mut Mapper,remote:u32,ir:Option<(f64,f64)>)->Vec<PlayerEvent>{
        let p=Profile{device:6,..Profile::default()};
        m.set_remote(remote);
        let mut v=vec![];m.update(&p,Snapshot{connected:true,held:0,..Snapshot::default()},ir,1.0/60.0,1.0,(640.0,480.0),|e|v.push(e));v
    }
    fn downs(v:&[PlayerEvent])->Vec<(MouseButton,f64,f64)>{v.iter().filter_map(|e|if let PlayerEvent::MouseDown{button,x,y,..}=e{Some((*button,*x,*y))}else{None}).collect()}
    fn ups(v:&[PlayerEvent])->usize{v.iter().filter(|e|matches!(e,PlayerEvent::MouseUp{..})).count()}
    #[test] fn remote_a_b_are_mouse_buttons_at_the_pointer(){
        let mut m=Mapper::default();m.remote_mouse=true;
        let v=step(&mut m,0,Some((100.0,50.0)));
        assert!(v.iter().any(|e|matches!(e,PlayerEvent::MouseMove{x,y} if *x==100.0&&*y==50.0)),"pointer moves the Flash mouse");
        assert_eq!(downs(&step(&mut m,1,Some((120.0,60.0)))),vec![(MouseButton::Left,120.0,60.0)],"A = left button at the pointer");
        assert!(downs(&step(&mut m,1,Some((120.0,60.0)))).is_empty(),"held: no repeat");
        assert_eq!(ups(&step(&mut m,0,Some((120.0,60.0)))),1);
        assert_eq!(downs(&step(&mut m,2,Some((120.0,60.0)))),vec![(MouseButton::Right,120.0,60.0)],"B = right button");
        assert_eq!(ups(&step(&mut m,0,Some((120.0,60.0)))),1);
        // other buttons (Plus, Minus, 1, 2, D-pad: bits 4.. ) do nothing
        let v=step(&mut m,(1<<4)|(1<<5)|(1<<10)|(1<<14)|(1<<15),Some((120.0,60.0)));
        assert!(v.iter().all(|e|matches!(e,PlayerEvent::MouseMove{..})),"{v:?}");
    }
    #[test] fn no_click_before_the_pointer_was_seen_and_quarantine(){
        let mut m=Mapper::default();m.remote_mouse=true;
        assert!(downs(&step(&mut m,1,None)).is_empty(),"no pointer yet: A does not click");
        step(&mut m,0,None);
        // leaving a menu with A still held: A counts only after it was released
        let _=step(&mut m,0,Some((10.0,10.0)));
        m.quarantine(Snapshot::default());
        assert!(downs(&step(&mut m,1,Some((10.0,10.0)))).is_empty());
        step(&mut m,0,Some((10.0,10.0)));
        assert_eq!(downs(&step(&mut m,1,Some((10.0,10.0)))).len(),1);
        // release() lets the button go and does not leave it latched
        let mut v=vec![];m.release(|e|v.push(e));assert_eq!(ups(&v),1);
        assert!(m.remote_mouse);
    }
    #[test] fn off_switch_is_the_old_behaviour(){
        let mut m=Mapper::default();
        assert!(downs(&step(&mut m,1,Some((5.0,5.0)))).is_empty(),"remote_mouse off: Wii Remote A does nothing in Flash (M116.2)");
    }
}

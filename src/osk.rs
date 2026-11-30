//! Native console keyboard geometry. No SWF display objects or game-memory access.
use crate::keyboard::descriptor;
use ruffle_core::events::LogicalKey;
pub const SHIFT:u8=250;
pub const DONE:u8=251;
pub const CANCEL:u8=252;
pub const ROWS:[&[u8];6]=[
    &[30,31,32,33,34,35,36,37,38,39],
    &[20,26,8,21,23,28,24,12,18,19],
    &[4,22,7,9,10,11,13,14,15,51],
    &[29,27,6,25,5,17,16,54,55,56],
    &[45,46,47,48,49,52,53,44,42,SHIFT],
    &[80,79,76,43,40,DONE,CANCEL],
];
/// Mission 111: `pointer_mode` / `anchor` / `hover` follow the shared menu rules (browser::Browser, mapping::Nav):
/// pointer mode highlights exactly the key under the pointer (none over empty space or without IR) and A types only
/// that key; directional mode shows the D-pad focus (`row`/`col`) and A types it; the first D-pad press after pointer use
/// only switches; the pointer takes over after it moves more than POINTER_SWITCH_PX from where the D-pad took over.
/// Until M110 a pointer moved onto empty space dropped to D-pad mode, so A typed the key last pointed at.
#[derive(Default)] pub struct Osk {pub row:usize,pub col:usize,pub shift:bool,pub pointer_mode:bool,anchor:Option<(f64,f64)>,hover:Option<(usize,usize)>}
impl Osk {
    pub fn selected(&self)->u8 {ROWS[self.row][self.col]}
    pub fn navigate(&mut self,dx:i32,dy:i32) {
        self.row=(self.row as i32+dy).rem_euclid(ROWS.len() as i32) as usize;
        self.col=(self.col as i32+dx).rem_euclid(ROWS[self.row].len() as i32) as usize;
    }
    /// Console starts (16,16), one leading space; cells 7 columns x 2 rows,
    /// font 8x16. Pointer coordinates are normalized to physical 640x480.
    pub fn point(&mut self,x:f64,y:f64)->bool {
        if !x.is_finite() || !y.is_finite() || x<24.0 || y<80.0 {return false;}
        let c=((x-24.0)/56.0) as usize;let r=((y-80.0)/32.0) as usize;
        if r>=ROWS.len() || c>=ROWS[r].len() {return false;}
        self.row=r;self.col=c;true
    }
    /// The key cell at (x, y) (physical 640x480), without changing the focus.
    pub fn hit(x:f64,y:f64)->Option<(usize,usize)> {
        if !x.is_finite() || !y.is_finite() || x<24.0 || y<80.0 {return None;}
        let c=((x-24.0)/56.0) as usize;let r=((y-80.0)/32.0) as usize;
        (r<ROWS.len() && c<ROWS[r].len()).then_some((r,c))
    }
    /// Mission 111: is the key at (r, c) shown as selected?
    pub fn marked(&self,r:usize,c:usize)->bool {
        if self.pointer_mode {self.hover==Some((r,c))} else {self.row==r && self.col==c}
    }
    /// Mission 111: one frame of navigation input (`pointer` in physical 640x480, None without IR). Returns the key A
    /// types this frame (if any) and whether the picture changed. B / HOME are the caller's.
    pub fn step(&mut self,down:u32,pointer:Option<(f64,f64)>)->(Option<u8>,bool) {
        use crate::controls::bit;
        let before=(self.row,self.col,self.pointer_mode,self.hover);
        if !self.pointer_mode {
            match (pointer,self.anchor) {
                (None,_)=>self.anchor=None,
                (Some(p),None)=>self.anchor=Some(p),
                (Some(p),Some(a))=>if (p.0-a.0).hypot(p.1-a.1)>crate::browser::mapping::POINTER_SWITCH_PX as f64 {self.pointer_mode=true;self.anchor=None;},
            }
        }
        self.hover=if self.pointer_mode {pointer.and_then(|(x,y)|Self::hit(x,y))} else {None};
        if let Some((r,c))=self.hover {self.row=r;self.col=c;}
        let dx=if down & bit::LEFT!=0 {-1}else if down & bit::RIGHT!=0 {1}else{0};
        let dy=if down & bit::UP!=0 {-1}else if down & bit::DOWN!=0 {1}else{0};
        if dx!=0 || dy!=0 {
            self.anchor=pointer;
            if self.pointer_mode {
                // switch only: reveals the focus (the key last under the pointer)
                self.pointer_mode=false;self.hover=None;
                return (None,true);
            }
            self.navigate(dx,dy);
        }
        let key=if down & bit::A==0 {None} else if self.pointer_mode {self.hover.map(|_|self.selected())} else {Some(self.selected())};
        (key,before!=(self.row,self.col,self.pointer_mode,self.hover))
    }
    pub fn label(&self,code:u8)->String {
        match code {
            SHIFT=>if self.shift {"SHIFT*"}else{"Shift"}.into(),DONE=>"Done".into(),CANCEL=>"Cancel".into(),
            44=>"Space".into(),42=>"Bksp".into(),76=>"Delete".into(),43=>"Tab".into(),40=>"Enter".into(),80=>"Left".into(),79=>"Right".into(),
            _=>match descriptor(code,0,if self.shift {1}else{0}).map(|d|d.logical_key) {Some(LogicalKey::Character(c))=>c.to_string(),_=>"?".into()}
        }
    }
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn layout_contains_typing_editing_and_close_keys() {
        let all:Vec<_>=ROWS.iter().flat_map(|r|r.iter().copied()).collect();
        for c in 4..=29 {assert!(all.contains(&c));}for c in 30..=39 {assert!(all.contains(&c));}
        for c in [SHIFT,DONE,CANCEL,44,42,40,76] {assert!(all.contains(&c));}
        let mut k=Osk::default();assert!(!k.point(f64::NAN,0.));assert!(!k.point(-1.,90.));assert!(k.point(25.,81.));assert_eq!(k.selected(),30);
        k.navigate(-1,-1);assert_eq!(k.row,5);assert_eq!(k.col,6);assert_eq!(k.selected(),CANCEL);
    }
    /// Mission 111 (O2): the keyboard's pointer highlight never sticks and A never types a key the pointer has left.
    #[test] fn m111_pointer_highlight_rules() {
        use crate::controls::bit;
        let mut k=Osk::default();
        let key=|r:usize,c:usize|(24.0+56.0*c as f64+20.0,80.0+32.0*r as f64+10.0);
        let empty=(600.0,10.0);
        assert_eq!(Osk::hit(empty.0,empty.1),None);
        assert!(k.marked(0,0),"directional focus shown at start");
        k.step(0,Some(empty));k.step(0,Some(key(1,2)));
        assert!(k.pointer_mode && k.marked(1,2) && !k.marked(0,0));
        assert_eq!(k.step(bit::A,Some(key(1,2))).0,Some(ROWS[1][2]));
        k.step(0,Some(empty));
        assert!((0..ROWS.len()).all(|r|(0..ROWS[r].len()).all(|c|!k.marked(r,c))));
        assert_eq!(k.step(bit::A,Some(empty)).0,None,"M110 typed the key last pointed at");
        assert_eq!(k.step(bit::A,None).0,None);
        k.step(0,Some(key(2,3)));assert_eq!(k.step(bit::A,Some(key(2,3))).0,Some(ROWS[2][3]));
        k.step(0,Some(empty));
        assert_eq!(k.step(bit::RIGHT,Some(empty)),(None,true));
        assert!(!k.pointer_mode && k.marked(2,3));
        k.step(bit::RIGHT,Some(empty));assert!(k.marked(2,4));
        assert_eq!(k.step(bit::A,Some(empty)).0,Some(ROWS[2][4]));
        k.step(0,Some((empty.0-4.0,empty.1+4.0)));assert!(!k.pointer_mode);
        k.step(0,Some(key(0,1)));assert!(k.pointer_mode && k.marked(0,1));
    }
}

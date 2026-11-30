// Console menus owned by the Wii player thread; Flash and audio are paused by the
// caller. The logic is in src/menu.rs (exercised on the PC); this file draws it and
// connects it to the hardware. Menus use button transitions only, so an opening
// button cannot activate a row, and nothing here reaches the running SWF.
use crate::gamepad::{self,Snapshot};
use crate::menu::{self,Handled,Line,MenuExit,MenuHost,PauseFlow,Picker,PickerResult,Present,Style};

fn controller_snapshot(index:u8)->Snapshot {
    let mut a=[0i32;6];unsafe{wiiflash_host_controller(index as u32,a.as_mut_ptr());}
    // Mission 117 (K4): test-only switch m117-test-kbd-present.txt = the USB keyboard (snapshot 6) counts as connected
    // (Dolphin's emulated USB keyboard is not visible to libogc; this lets a run test the Wii Remote pointer path).
    Snapshot{connected:a[0]!=0||(index==6&&crate::m117::test_kbd_present()),held:a[1]as u32,axes:[a[2]as f32/1000.0,a[3]as f32/1000.0,a[4]as f32/1000.0,a[5]as f32/1000.0]}
}

fn controller_has_sticks(index:u8)->bool {let mut a=[0i32;6];unsafe{wiiflash_host_controller(index as u32,a.as_mut_ptr());}a[0]&2!=0}

fn present()->Present {
    Present{
        remote:controller_snapshot(0).connected,
        nunchuk:controller_has_sticks(0),
        classic:controller_snapshot(5).connected,
        gamecube:std::array::from_fn(|i|controller_snapshot(i as u8+1).connected),
        usb_keyboard:controller_snapshot(6).connected,
    }
}

/// Mission 89: Wii Remote 2 (snapshot 7, Nunchuk flag) and the Classic Controller on it (snapshot 8).
fn present2()->crate::player2::Present2 {
    crate::player2::Present2{remote:controller_snapshot(7).connected,nunchuk:controller_has_sticks(7),classic:controller_snapshot(8).connected}
}

/// Break a line at spaces so it fits the console.
fn wrap_text(text:&str,width:usize)->Vec<String> {
    let mut out=Vec::new();
    let mut rest=text.trim_end();
    while rest.len()>width {
        let cut=rest[..width].rfind(' ').filter(|c|*c>0).unwrap_or(width);
        out.push(rest[..cut].to_string());
        rest=rest[cut..].trim_start();
    }
    out.push(rest.to_string());
    out
}

/// Draw a menu with highlighted rows. Selected rows also carry a '>' marker, so the
/// selection stays visible whatever colours the console shows.
fn draw_lines(lines:&[Line]) {
    const WIDTH:usize=COLS-3;
    const NORMAL:&str="\x1b[37;40m";
    let mut out=String::from(NORMAL);
    out.push_str("\x1b[2J\x1b[1;1H");
    let mut rows=0;
    for l in lines {
        let text=clean(&l.text,400);
        match l.style {
            Style::Selected=>{
                let mut shown=text;shown.truncate(WIDTH);
                let _=writeln!(out,"\x1b[37;44m > {shown:<WIDTH$}{NORMAL}");
                rows+=1;
            }
            style=>{
                let color=match style {Style::Title=>"\x1b[33;40m",Style::Help=>"\x1b[36;40m",Style::Warn=>"\x1b[31;40m",_=>NORMAL};
                out.push_str(color);
                for part in wrap_text(&text,WIDTH) {
                    if rows<27 {let _=writeln!(out,"   {part}");}
                    rows+=1;
                }
                out.push_str(NORMAL);
            }
        }
    }
    unsafe{wgx_console_redraw_begin()};puts(&out);unsafe{wgx_console_redraw_end()};
}

/// Mission 79: the controller list, shown before EVERY game launch (also when a profile is saved). `current` is the
/// entry highlighted first when it is connected (otherwise the most specific connected controller). Returns the
/// confirmed entry, or None when the user backs out (B or HOME) to the game list. Nothing is written here: the
/// caller looks up the saved mappings for the game and this controller.
/// Mission 118: what the controller list returned.
enum PickOutcome {
    Chosen((menu::Choice,Present)),
    Cancel,
    /// the extra row ("Change start file")
    Extra,
}

fn run_picker(game:&str,current:Option<menu::Choice>,extra:Option<String>)->PickOutcome {
    menu_release_gate();
    input();
    let mut last=present();
    let mut picker=Picker::new(&last,current,"Back to game list");
    if let Some(x)=extra {picker=picker.with_extra(x);}
    let mut dirty=true;
    loop {
        if dirty {draw_lines(&picker.lines(game,&last));dirty=false;}
        unsafe{wiiflash_host_vsync();wiiflash_host_keyboard_flush();}
        let(d,h,_)=input();
        let now=present();
        if now!=last {last=now;dirty=true;}
        match picker.handle(d,h,&last) {
            PickerResult::None=>{},
            PickerResult::Redraw=>dirty=true,
            PickerResult::Cancel=>return PickOutcome::Cancel,
            PickerResult::Extra=>return PickOutcome::Extra,
            PickerResult::Confirm(choice)=>return PickOutcome::Chosen((choice,last)),
        }
    }
}

/// Mission 79: the per-game, per-controller profile file: sd:/wiiflash/config/controls/<game sha256>.<entry>.txt.
/// The pre-M79 per-game file (<game sha256>.txt) is only read, never rewritten.
fn controller_profile_path(base:&str,choice:menu::Choice)->PathBuf {menu::profile_path(base,choice)}

/// Mission 80: "Would you like to configure your controls before playing?" (no controls saved for this game and
/// controller). B / HOME: back to the game list; the game is not started.
fn run_setup_prompt(game:&str,choice:menu::Choice,legacy:bool)->menu::SetupChoice {
    menu_release_gate();
    input();
    let mut s=menu::SetupPrompt::new(choice,legacy);
    let mut dirty=true;
    loop {
        if dirty {draw_lines(&s.lines(game));dirty=false;}
        unsafe{wiiflash_host_vsync();wiiflash_host_keyboard_flush();}
        let(d,h,_)=input();
        match s.handle(d,h) {
            menu::SetupChoice::None=>{},
            menu::SetupChoice::Redraw=>dirty=true,
            c=>return c,
        }
    }
}

/// Mission 80: the horizontal Wii Remote mapping screen's files beside boot.dol. The layout is also built into boot.dol;
/// the artwork is not (without it the text list is used).
/// Mission 111: from the app folder (crate::appdir), no longer a hard-coded folder name.
fn mapping_dirs()->Vec<String>{crate::appdir::sub_dirs("mapping")}
/// Free heap needed before the artwork is decoded (PNG bytes, the decoded copy and the 1.2 MiB texture coexist briefly).
const MAPPING_MIN_FREE:usize=4<<20;
/// Mission 82: extra free heap needed to decode the Nunchuk pop-up artwork (1024 x 690 RGBA = 2.8 MiB decoded, kept as
/// a ~0.95 MiB texture). Without it the pop-up is drawn as a plain panel (it still works).
const POPUP_MIN_FREE:usize=6<<20;
/// Mission 82: which graphical screen a controller choice uses.
/// Mission 86: the Wii Pro Controller choice (Classic Controller Pro) has its own screen.
fn map_kind(choice:menu::Choice)->crate::browser::mapping::MapKind {
    match choice {
        menu::Choice::RemoteHorizontal=>crate::browser::mapping::MapKind::Horizontal,
        menu::Choice::ProController=>crate::browser::mapping::MapKind::Classic,
        // Mission 87: the GameCube Controller screen (any port).
        menu::Choice::GameCube=>crate::browser::mapping::MapKind::GameCube,
        _=>crate::browser::mapping::MapKind::Vertical,
    }
}
/// Mission 86: the Analog / Shoulder Mapping pop-up artwork is 400 x 330 RGBA (0.5 MiB decoded, kept 1:1 as a
/// 0.5 MiB texture), so it needs far less headroom than the Nunchuk artwork.
const CLASSIC_POPUP_MIN_FREE:usize=2<<20;
/// Mission 82: one design (layout + artwork). Layout: the app folder's copy, else the built-in copy. Artwork: required.
fn mapping_design(a:&crate::browser::mapping::MapAssets)->Result<(crate::browser::mapping::MapLayout,wiiflash_gx::texels::TexImage,String),String> {
    use crate::browser::mapping as m;
    let mut found=None;
    let mut errs=Vec::new();
    for dir in mapping_dirs() {
        let path=format!("{dir}/{}",a.layout);
        match std::fs::read(&path).map_err(|e|format!("{path}: {e}")).and_then(|b|m::parse_layout(&String::from_utf8_lossy(&b),a.kind)) {
            Ok(l) if l.canvas==a.canvas&&l.background_file==a.background=>{found=Some((l,path));break;},
            Ok(_)=>errs.push(format!("{path}: wrong canvas or artwork name")),
            Err(e)=>errs.push(e),
        }
    }
    let (layout,from)=match found {
        Some(x)=>x,
        None=>(m::parse_layout(m::embedded_layout(a),a.kind).map_err(|e|format!("built-in layout: {e}"))?,format!("built-in layout ({})",errs.join("; "))),
    };
    let mut last=String::from("artwork missing");
    for dir in mapping_dirs() {
        let path=format!("{dir}/{}",a.background);
        match std::fs::metadata(&path) {
            Ok(md) if md.len()>BROWSER_PNG_MAX=>{last=format!("{} is larger than 4 MiB",a.background);continue;},
            Ok(_)=>{},
            Err(e)=>{last=format!("{path}: {e}");continue;},
        }
        let png=match std::fs::read(&path) {Ok(b)=>b,Err(e)=>{last=format!("{path}: {e}");continue;}};
        let tex=m::background_for(&png,a.canvas).map_err(|e|format!("{}: {e}",a.background))?;
        return Ok((layout,tex,format!("{from}, artwork {path}")));
    }
    Err(last)
}
/// Mission 82: the screen for `kind`: on a 16:9 screen the native 854 x 480 design, falling back to the 4:3 design
/// (pillarboxed, as in M81) when the 16:9 files are missing or invalid; on 4:3 only the 4:3 design.
fn mapping_assets_for(kind:crate::browser::mapping::MapKind,wide:bool)->Result<(crate::browser::mapping::MapLayout,wiiflash_gx::texels::TexImage,String),String> {
    use crate::browser::mapping as m;
    let room=heap_limit().saturating_sub(heap_current());
    if heap_limit()!=0 && room<MAPPING_MIN_FREE {return Err(format!("not enough free memory ({} KiB)",room/1024));}
    let mut errs=Vec::new();
    for a in m::asset_candidates(kind,wide) {
        match mapping_design(&a) {
            Ok((l,t,from))=>{crate::appdir::ui_note(true);return Ok((l,t,if errs.is_empty() {from} else {format!("{from} (fallback after: {})",errs.join("; "))}))},
            Err(e)=>{crate::appdir::ui_note(false);errs.push(format!("{} x {} design: {e}",a.canvas.0,a.canvas.1))},
        }
    }
    Err(errs.join("; "))
}
/// Mission 82: the Nunchuk pop-up layout (app folder, else built in) and, memory permitting, its artwork.
fn popup_assets(view_canvas:(u32,u32))->(Option<crate::browser::mapping::PopupLayout>,Option<wiiflash_gx::texels::TexImage>,String) {
    popup_assets_for(crate::browser::mapping::PopKind::Nunchuk,view_canvas)
}
/// Mission 86: any pop-up's layout (app folder, else built in) and, memory permitting, its artwork. Nunchuk exactly as
/// in M82/M83; Analog / Shoulder Mapping with their own files and placement (PopupView::for_popup).
fn popup_assets_for(kind:crate::browser::mapping::PopKind,view_canvas:(u32,u32))->(Option<crate::browser::mapping::PopupLayout>,Option<wiiflash_gx::texels::TexImage>,String) {
    use crate::browser::mapping as m;
    let (layout_file,art_file)=(kind.layout_file(),kind.art_file());
    let mut layout=None;
    let mut note=Vec::new();
    for dir in mapping_dirs() {
        let path=format!("{dir}/{layout_file}");
        match std::fs::read(&path).map_err(|e|format!("{path}: {e}")).and_then(|b|m::parse_popup_layout_for(&String::from_utf8_lossy(&b),kind)) {
            Ok(l) if l.background_file==art_file=>{layout=Some(l);note.push(format!("pop-up layout {path}"));break;},
            Ok(_)=>note.push(format!("{path}: wrong artwork name")),
            Err(e)=>note.push(e),
        }
    }
    if layout.is_none() {
        match m::parse_popup_layout_for(kind.embedded_layout(),kind) {
            Ok(l)=>{layout=Some(l);note.push(format!("built-in {} layout",kind.title()));},
            Err(e)=>{note.push(format!("built-in {} layout: {e}",kind.title()));return (None,None,note.join("; "));},
        }
    }
    let l=layout.unwrap();
    let room=heap_limit().saturating_sub(heap_current());
    let need=if kind==m::PopKind::Nunchuk {POPUP_MIN_FREE} else {CLASSIC_POPUP_MIN_FREE};
    if heap_limit()!=0 && room<need {
        note.push(format!("pop-up artwork skipped: {} KiB free",room/1024));
        return (Some(l),None,note.join("; "));
    }
    let view=m::PopupView::for_popup(view_canvas,&l);
    for dir in mapping_dirs() {
        let path=format!("{dir}/{art_file}");
        match std::fs::metadata(&path) {
            Ok(md) if md.len()>BROWSER_PNG_MAX=>{note.push(format!("{path} is larger than 4 MiB"));continue;},
            Ok(_)=>{},
            Err(e)=>{note.push(format!("{path}: {e}"));continue;},
        }
        let png=match std::fs::read(&path) {Ok(b)=>b,Err(e)=>{note.push(format!("{path}: {e}"));continue;}};
        match m::popup_texture(&png,l.size,&view) {
            Ok(t)=>{note.push(format!("pop-up artwork {path} as {} x {}",t.w,t.h));return (Some(l),Some(t),note.join("; "));},
            Err(e)=>{note.push(format!("{path}: {e}"));},
        }
    }
    (Some(l),None,note.join("; "))
}
/// Mission 83: the silver capsule button masters from the app folder (each must decode as a capsule picture); any that
/// is missing or invalid keeps the copy built into boot.dol.
fn button_skins()->(Vec<crate::browser::mapping::ButtonSkin>,String) {
    use crate::browser::mapping as m;
    let mut skins=Vec::new();
    let mut note=Vec::new();
    for (i,name) in m::BUTTON_FILES.iter().enumerate() {
        let mut got=None;
        for dir in mapping_dirs() {
            let path=format!("{dir}/{name}");
            match std::fs::read(&path).map_err(|e|e.to_string()).and_then(|b|m::ButtonSkin::decode(&b)) {
                Ok(s)=>{got=Some(s);note.push(format!("button {path}"));break;},
                Err(e)=>note.push(format!("{path}: {e}")),
            }
        }
        if got.is_none() {
            got=m::ButtonSkin::decode(m::embedded_button_png(i)).ok();
            note.push(format!("built-in {name}"));
        }
        skins.extend(got);
    }
    (skins,note.join("; "))
}

/// Mission 80: the graphical button-mapping screen for the HORIZONTAL Wii Remote. Draws on `dev`: before a game the
/// attached device, from the HOME menu the paused game's own device (its display frame and AA are restored after).
/// Menu input is raw button bits; nothing reaches the game. `save` persists a Save (Err keeps the screen open).
/// Ok(Some(p)): saved; Ok(None): left without saving; Err: cannot open (missing artwork, memory).
/// Mission 89: `note` (not empty) is shown in the picture when the screen opens (Player 2's screens say so).
fn run_mapping_screen(dev:&mut OgcDevice,kind:crate::browser::mapping::MapKind,title:&str,note:&str,current:&gamepad::Profile,defaults:&gamepad::Profile,mut save:impl FnMut(&gamepad::Profile)->Result<(),String>)->Result<Option<gamepad::Profile>,String> {
    use crate::browser::mapping::{MapAction,MapEditor,MapInput,MapKind,MapRenderer};
    // Mission 82: the design for this screen and the device's aspect (16:9 = logical 854 x 480).
    let (lw,lh)=wiiflash_gx::device::GxDevice::dims(&*dev);
    let wide=crate::browser::Aspect::for_screen(lw,lh)==crate::browser::Aspect::Wide;
    let (layout,tex,from)=mapping_assets_for(kind,wide)?;
    let canvas=layout.canvas;
    let color=crate::browser::load_prefs(Path::new(BROWSER_PREFS));
    let prev_frame=dev.display_frame();
    let aa=dev.frame_passes()>1;
    dev.set_display_frame(None);
    if aa {dev.set_hardware_aa(false);}
    let mut ed=MapEditor::new(layout,current.clone(),defaults.clone(),color,&crate::browser::ascii(title));
    if !note.is_empty() {ed.set_note(crate::browser::ascii(note));}
    // Mission 83: the callouts' white boxes, measured once on the artwork (the layout says where, the artwork how big).
    ed.measure_callouts(&tex);
    let mut r=MapRenderer::with_canvas(&mut *dev,Some(tex),canvas);
    let (skins,skin_note)=button_skins();
    r.set_button_skins(skins);
    let mut popup_note=String::new();
    // Mission 86: Vertical attaches the Nunchuk pop-up (as before), Classic the Analog and Shoulder Mapping pop-ups.
    // Mission 87: GameCube the Analog Mapping pop-up (Control Stick / C-Stick) and the GameCube Shoulder Mapping pop-up.
    for pk in kind.popups() {
        let (pl,pt,note)=popup_assets_for(*pk,canvas);
        if !popup_note.is_empty() {popup_note.push_str("; ");}
        popup_note.push_str(&note);
        r.set_popup_for(&mut *dev,*pk,pt);
        if let Some(pl)=pl {ed=ed.with_popup(pl);}
    }
    say!("[M83] mapping screen ({}, {} x {} design, screen {lw} x {lh}): {from}; {popup_note}; {skin_note}; view {:?}; textures {} KiB; heap {} KiB",kind.name(),canvas.0,canvas.1,r.view(),r.bytes()/1024,kib(heap_current()));
    menu_release_gate();
    input();
    let mut shown=false;
    let result=loop {
        let(down,held,ir)=input();
        unsafe{wiiflash_host_keyboard_flush();}
        let pointer=ir.map(|(x,y)|r.view().to_design(x as f32,y as f32));
        match ed.update(&MapInput{down,held,pointer}) {
            MapAction::Save(p)=>match save(&p) {
                Ok(())=>break Some(p),
                Err(e)=>ed.set_error(format!("Could not save ({e}). Try again, or B to leave.")),
            },
            MapAction::Exit=>break None,
            MapAction::Redraw|MapAction::None=>{},
        }
        if ed.take_dirty()||!shown {
            r.draw(&mut *dev,&ed);
            if !shown {dev.show_console(false);shown=true;}
        }
        unsafe{wiiflash_host_vsync()};
    };
    say!("[M80] mapping screen closed after {} drawn frames: {}",r.frames_drawn,if result.is_some() {"saved"} else {"not saved"});
    drop(r); // GX has finished (end_frame waits): the artwork texture is freed now
    dev.show_console(true);
    if aa {dev.set_hardware_aa(true);}
    dev.set_display_frame(prev_frame);
    menu_release_gate();
    Ok(result)
}

/// Mission 85: the graphical mapping screen of a controller choice (USB Keyboard: the keyboard screen).
fn run_any_mapping_screen(dev:&mut OgcDevice,choice:menu::Choice,title:&str,current:&gamepad::Profile,defaults:&gamepad::Profile,save:impl FnMut(&gamepad::Profile)->Result<(),String>)->Result<Option<gamepad::Profile>,String> {
    if choice==menu::Choice::UsbKeyboard {run_usb_keyboard_screen(dev,title,current,defaults,save)} else {run_mapping_screen(dev,map_kind(choice),title,"",current,defaults,save)}
}
/// Mission 89: Player 2's mapping screen: the same artwork and screen as Player 1's for that controller type (Player 2
/// never uses the USB keyboard), opened on Player 2's profile with a "Player 2" note.
fn run_player2_mapping_screen(dev:&mut OgcDevice,choice:menu::Choice,title:&str,current:&gamepad::Profile,defaults:&gamepad::Profile)->Result<Option<gamepad::Profile>,String> {
    run_mapping_screen(dev,map_kind(choice),title,"Player 2 mappings (Save: Player 2 only)",current,defaults,|_|Ok(()))
}
/// Mission 85: the USB keyboard design (layout: app folder, else built in; artwork: required). The 4:3 layout may name
/// the artwork by its earlier name ("example 5.png"); the file read is always the expected name.
fn usb_keyboard_design(a:&crate::browser::mapping::usbkbd::KbAssets)->Result<(crate::browser::mapping::usbkbd::KbLayout,wiiflash_gx::texels::TexImage,String),String> {
    use crate::browser::mapping as m;
    use m::usbkbd as k;
    let mut found=None;
    let mut errs=Vec::new();
    for dir in mapping_dirs() {
        let path=format!("{dir}/{}",a.layout);
        match std::fs::read(&path).map_err(|e|format!("{path}: {e}")).and_then(|b|k::parse_kb_layout(&String::from_utf8_lossy(&b))) {
            Ok(l) if l.canvas==a.canvas&&k::kb_background_matches(&l.background_file,a)=>{found=Some((l,path));break;},
            Ok(_)=>errs.push(format!("{path}: wrong canvas or artwork name")),
            Err(e)=>errs.push(format!("{path}: {e}")),
        }
    }
    let (layout,from)=match found {
        Some(x)=>x,
        None=>(k::parse_kb_layout(k::kb_embedded_layout(a)).map_err(|e|format!("built-in layout: {e}"))?,format!("built-in layout ({})",errs.join("; "))),
    };
    let mut last=String::from("artwork missing");
    for dir in mapping_dirs() {
        let path=format!("{dir}/{}",a.background);
        match std::fs::metadata(&path) {
            Ok(md) if md.len()>BROWSER_PNG_MAX=>{last=format!("{} is larger than 4 MiB",a.background);continue;},
            Ok(_)=>{},
            Err(e)=>{last=format!("{path}: {e}");continue;},
        }
        let png=match std::fs::read(&path) {Ok(b)=>b,Err(e)=>{last=format!("{path}: {e}");continue;}};
        let tex=m::background_for(&png,a.canvas).map_err(|e|format!("{}: {e}",a.background))?;
        return Ok((layout,tex,format!("{from}, artwork {path}")));
    }
    Err(last)
}
/// Mission 85: read pending USB keyboard events for the keyboard mapping screen (bounded). `held` tracks keys down so
/// only a NEW press is reported (auto-repeat and held keys never select again); a disconnect clears it.
fn usb_key_presses(held:&mut [bool;256],mut press:impl FnMut(u8)) {
    let mut out=[0u32;4];
    let mut n=0;
    while n<64&&unsafe{wiiflash_host_keyboard_event(out.as_mut_ptr())}!=0 {
        n+=1;
        let code=(out[1]&0xff) as usize;
        match out[0] {
            1=>*held=[false;256],
            2=>if !held[code] {held[code]=true;press(code as u8);},
            3=>held[code]=false,
            _=>{},
        }
    }
}
/// Mission 85: the graphical USB keyboard mapping screen. Wii Remote input as on the other mapping screens; USB
/// keyboard key presses are READ here (not passed to any game): a new press selects that key (switching tabs), never
/// changes a value, never presses Back / Reset / Save; held keys, auto-repeat and releases do nothing; keys pressed
/// while the list or question is open are ignored. Unplugging the keyboard only updates the instruction.
fn run_usb_keyboard_screen(dev:&mut OgcDevice,title:&str,current:&gamepad::Profile,defaults:&gamepad::Profile,mut save:impl FnMut(&gamepad::Profile)->Result<(),String>)->Result<Option<gamepad::Profile>,String> {
    use crate::browser::mapping::{MapAction,MapInput,MapRenderer};
    use crate::browser::mapping::usbkbd as k;
    let (lw,lh)=wiiflash_gx::device::GxDevice::dims(&*dev);
    let wide=crate::browser::Aspect::for_screen(lw,lh)==crate::browser::Aspect::Wide;
    let room=heap_limit().saturating_sub(heap_current());
    if heap_limit()!=0 && room<MAPPING_MIN_FREE {return Err(format!("not enough free memory ({} KiB)",room/1024));}
    let mut errs=Vec::new();
    let mut design=None;
    for a in k::kb_asset_candidates(wide) {
        match usb_keyboard_design(&a) {
            Ok(d)=>{crate::appdir::ui_note(true);design=Some(d);break;},
            Err(e)=>{crate::appdir::ui_note(false);errs.push(format!("{} x {} design: {e}",a.canvas.0,a.canvas.1))},
        }
    }
    let (layout,tex,from)=design.ok_or_else(||errs.join("; "))?;
    let canvas=layout.canvas;
    let color=crate::browser::load_prefs(Path::new(BROWSER_PREFS));
    let prev_frame=dev.display_frame();
    let aa=dev.frame_passes()>1;
    dev.set_display_frame(None);
    if aa {dev.set_hardware_aa(false);}
    let mut ed=k::KbEditor::new(layout,current.clone(),defaults.clone(),color,&crate::browser::ascii(title));
    let mut r=MapRenderer::with_canvas(&mut *dev,Some(tex),canvas);
    let (skins,skin_note)=button_skins();
    r.set_button_skins(skins);
    say!("[M85] USB keyboard mapping screen ({} x {} design, screen {lw} x {lh}): {from}; {skin_note}; view {:?}; heap {} KiB",canvas.0,canvas.1,r.view(),kib(heap_current()));
    menu_release_gate();
    input();
    // keys already queued or held when the screen opens never select anything (only new presses do)
    let mut held=[false;256];
    usb_key_presses(&mut held,|_|{});
    let mut shown=false;
    let result=loop {
        let(down,held_b,ir)=input();
        usb_key_presses(&mut held,|code|ed.physical_key(code));
        ed.set_connected(unsafe{wiiflash_host_keyboard_connected()}!=0);
        let pointer=ir.map(|(x,y)|r.view().to_design(x as f32,y as f32));
        match ed.update(&MapInput{down,held:held_b,pointer}) {
            MapAction::Save(p)=>match save(&p) {
                Ok(())=>break Some(p),
                Err(e)=>ed.set_error(format!("Could not save ({e}). Try again, or B to leave.")),
            },
            MapAction::Exit=>break None,
            MapAction::Redraw|MapAction::None=>{},
        }
        if ed.take_dirty()||!shown {
            r.draw_kb(&mut *dev,&ed);
            if !shown {dev.show_console(false);shown=true;}
        }
        unsafe{wiiflash_host_vsync()};
    };
    say!("[M85] USB keyboard mapping screen closed after {} drawn frames ({} key sheets): {}",r.frames_drawn,r.kb_sheet_builds(),if result.is_some() {"saved"} else {"not saved"});
    drop(r);
    unsafe{wiiflash_host_keyboard_flush();}
    dev.show_console(true);
    if aa {dev.set_hardware_aa(true);}
    dev.set_display_frame(prev_frame);
    menu_release_gate();
    Ok(result)
}

/// Mission 80: Controller Settings before a game starts (no player yet); only the controller rows are used.
struct SetupHost {path:PathBuf,defaults:gamepad::Profile}
impl MenuHost for SetupHost {
    fn present(&self)->Present {present()}
    fn audio_on(&self)->bool {false}
    fn muted(&self)->bool {false}
    fn toggle_mute(&mut self) {}
    fn right_first(&self)->bool {false}
    fn toggle_stereo(&mut self) {}
    fn text_smoothing(&self)->bool {false}
    fn toggle_text_smoothing(&mut self) {}
    fn edge_smoothing(&self)->bool {false}
    fn toggle_edge_smoothing(&mut self) {}
    fn adaptive_resolution(&self)->Option<bool> {None}
    fn toggle_adaptive_resolution(&mut self) {}
    fn hardware_aa(&self)->Option<bool> {None}
    fn toggle_hardware_aa(&mut self) {}
    fn aa_preset(&self)->Option<&'static str> {None}
    fn step_aa_preset(&mut self,_step:i32) {}
    fn auto_keyboard(&self)->bool {AUTO_OSK.load(Relaxed)}
    fn toggle_auto_keyboard(&mut self) {AUTO_OSK.store(!AUTO_OSK.load(Relaxed),Relaxed);}
    fn cpu_compiled(&self)->bool {false}
    fn cpu_on(&self)->bool {false}
    fn toggle_cpu(&mut self) {}
    fn diag_lines(&mut self,_page:usize)->Vec<String> {Vec::new()}
    fn save_profile(&mut self,p:&gamepad::Profile)->Result<(),String> {gamepad::save_profile(&self.path,p).map_err(|e|e.to_string())}
    fn default_profile(&self,_device:u8)->gamepad::Profile {self.defaults.clone()}
}

/// Mission 80: "Configure Controls" before the game starts. Horizontal Wii Remote: the graphical screen (Save writes
/// the profile for this game and controller, then the game starts). Other controllers, or when the artwork cannot be
/// shown: Controller Settings (Save for This Game and Play). Some(p): saved, play with it; None: back to the question.
fn configure_before_play(game:&str,choice:menu::Choice,current:&gamepad::Profile,defaults:&gamepad::Profile,path:&Path,keep_mappings:bool)->Option<gamepad::Profile> {
    if choice.graphical_mapping(current.device) {
        let reset=menu::reset_profile(defaults,current,&present(),keep_mappings);
        match unsafe {OgcDevice::attach()} {
            Some(mut dev)=>match run_any_mapping_screen(&mut dev,choice,game,current,&reset,|p|gamepad::save_profile(path,p).map_err(|e|e.to_string())) {
                Ok(r)=>return r,
                Err(e)=>say!("[M80] mapping screen not available ({e}); Controller Settings list instead"),
            },
            None=>say!("[M80] mapping screen: graphics not ready; Controller Settings list instead"),
        }
    }
    let mut flow=menu::PauseFlow::setup(game,current.clone(),keep_mappings);
    let mut host=SetupHost{path:path.to_path_buf(),defaults:defaults.clone()};
    match run_pause_flow(&mut flow,&mut host) {
        MenuExit::Resume=>Some(flow.profile.clone()),
        _=>None,
    }
}

fn run_pause_flow(flow:&mut PauseFlow,host:&mut dyn MenuHost)->MenuExit {
    stage(9);
    menu_release_gate();
    let mut last=(present(),present2());
    let mut dirty=true;
    loop {
        if dirty {draw_lines(&flow.lines(&*host));dirty=false;}
        unsafe{wiiflash_host_vsync();wiiflash_host_keyboard_flush();}
        let(d,h,_)=input();
        let now=(present(),present2()); // Mission 89: Wii Remote 2 plugged / unplugged redraws the Player 2 list
        if now!=last {last=now;dirty=true;}
        match flow.handle(d,h,host) {
            Handled::None=>{},
            Handled::Redraw=>dirty=true,
            Handled::Exit(e)=>{stage(7);return e;},
        }
    }
}

//! WiiFlash Mission 109: bytecode-level tests. Each script runs in a fresh player twice, with every M109 change on and
//! with all of them off (M108 behaviour); the observable results (a string built by the script and the variables it
//! sets) must be identical, and the M109 counters must show that the new paths actually ran.
use crate::avm1::activation::{Activation, ActivationIdentifier};
use crate::avm1::{Avm1, Value};
use crate::display_object::TDisplayObject;
use crate::tag_utils::{SwfMovieData, SwfSlice};
use crate::wiiflash_m109 as m9;
use std::sync::atomic::Ordering::Relaxed;

// --- a tiny AVM1 assembler -------------------------------------------------------------------------------------
fn rec(op: u8, body: &[u8]) -> Vec<u8> {
    let mut v = vec![op];
    v.extend_from_slice(&(body.len() as u16).to_le_bytes());
    v.extend_from_slice(body);
    v
}
enum P<'a> { C(u8), R(u8), I(i32), S(&'a str), D(f64), U, N, B(bool) }
fn push(vals: &[P]) -> Vec<u8> {
    let mut b = Vec::new();
    for v in vals {
        match v {
            P::C(i) => { b.push(8); b.push(*i); }
            P::R(r) => { b.push(4); b.push(*r); }
            P::I(i) => { b.push(7); b.extend_from_slice(&i.to_le_bytes()); }
            P::S(s) => { b.push(0); b.extend_from_slice(s.as_bytes()); b.push(0); }
            P::D(d) => { b.push(6); let x = d.to_bits().rotate_left(32); b.extend_from_slice(&x.to_le_bytes()); }
            P::U => b.push(3),
            P::N => b.push(2),
            P::B(x) => { b.push(5); b.push(*x as u8); }
        }
    }
    rec(0x96, &b)
}
fn pool(names: &[&str]) -> Vec<u8> {
    let mut b = (names.len() as u16).to_le_bytes().to_vec();
    for n in names { b.extend_from_slice(n.as_bytes()); b.push(0); }
    rec(0x88, &b)
}
/// DefineFunction2: name, (register, name) params, register count, flags, body.
fn func2(name: &str, params: &[(u8, &str)], regs: u8, flags: u16, body: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(name.as_bytes()); b.push(0);
    b.extend_from_slice(&(params.len() as u16).to_le_bytes());
    b.push(regs);
    b.extend_from_slice(&flags.to_le_bytes());
    for (r, n) in params { b.push(*r); b.extend_from_slice(n.as_bytes()); b.push(0); }
    b.extend_from_slice(&(body.len() as u16).to_le_bytes());
    let mut v = rec(0x8e, &b);
    v.extend_from_slice(body);
    v
}
fn jump_if(off: i16) -> Vec<u8> { rec(0x9d, &off.to_le_bytes()) }
const GETVAR: u8 = 0x1c; const SETVAR: u8 = 0x1d; const GETMEM: u8 = 0x4e; const SETMEM: u8 = 0x4f; const ADD2: u8 = 0x47;
const CALLFN: u8 = 0x3d; const CALLMETH: u8 = 0x52; const RET: u8 = 0x3e; const POP: u8 = 0x17; const LESS2: u8 = 0x48;
const NOT: u8 = 0x12; const INITOBJ: u8 = 0x43; const DEFLOCAL: u8 = 0x3c; const SETTARGET2: u8 = 0x20;
const SUPPRESS: u16 = (1 << 3) | (1 << 5); // SUPPRESS_ARGUMENTS | SUPPRESS_SUPER

fn cat(parts: &[Vec<u8>]) -> Vec<u8> { parts.concat() }
fn op(o: u8) -> Vec<u8> { vec![o] }
/// out = out + <code pushing one value>
fn append(value: Vec<u8>) -> Vec<u8> {
    cat(&[push(&[P::S("out"), P::S("out")]), op(GETVAR), value, op(ADD2), push(&[P::S(",")]), op(ADD2), op(SETVAR)])
}

/// An uncompressed SWF 8 with one DoAction tag holding `code` (+ End action) and one frame.
fn swf(code: &[u8]) -> Vec<u8> {
    let mut action = code.to_vec();
    action.push(0);
    let mut body = vec![0x00, 0x00, 0x18, 0x01, 0x00]; // empty RECT, 24 fps, 1 frame
    body.extend_from_slice(&((12u16 << 6) | 0x3f).to_le_bytes());
    body.extend_from_slice(&(action.len() as u32).to_le_bytes());
    body.extend_from_slice(&action);
    body.extend_from_slice(&(1u16 << 6).to_le_bytes()); // ShowFrame
    body.extend_from_slice(&0u16.to_le_bytes()); // End
    let mut f = b"FWS".to_vec();
    f.push(8);
    f.extend_from_slice(&((body.len() + 8) as u32).to_le_bytes());
    f.extend_from_slice(&body);
    f
}

fn set_all(on: bool) {
    m9::CALL.store(on, Relaxed);
    m9::MEMBER.store(on, Relaxed);
    m9::FUSE.store(on, Relaxed);
}

/// Runs `code` as the root DoAction and returns the listed root variables, as strings.
fn run(code: &[u8], vars: &[&str]) -> Vec<String> {
    let bytes = swf(code);
    let data = SwfMovieData::from_data(&bytes, "file:///m109.swf".into(), None, None).expect("test swf");
    let player = crate::player::PlayerBuilder::new().with_movie(data).build();
    let mut player = player.lock().unwrap();
    let mut out = Vec::new();
    player.mutate_with_update_context(|context| {
        let root = context.stage.root_clip().expect("root");
        let slice = SwfSlice::from(root.movie());
        let all = slice.as_ref();
        let at = all.windows(code.len()).position(|w| w == code).expect("code in swf");
        let code_slice = slice.to_subslice(&all[at..at + code.len() + 1]);
        Avm1::run_stack_frame_for_action(root, "[M109 test]", code_slice, context);
        let mut activation = Activation::from_nothing(context, ActivationIdentifier::root("[M109 read]"), root);
        let obj = root.object1().unwrap();
        for v in vars {
            let key = crate::string::AvmString::new_utf8(activation.gc(), *v); let val: Value = obj.get(key, &mut activation).unwrap();
            out.push(val.coerce_to_string(&mut activation).unwrap().to_string());
        }
    });
    out
}

fn compare(name: &str, code: &[u8], vars: &[&str]) -> ([u32; m9::N], Vec<String>) {
    set_all(false);
    let off = run(code, vars);
    set_all(true);
    let before = m9::peek();
    let on = run(code, vars);
    let after = m9::peek();
    assert_eq!(on, off, "{name}: M109 on and off differ");
    (core::array::from_fn(|i| after[i].wrapping_sub(before[i])), on)
}

/// One test (the switches are global): kept scopes, fused pushes, and their refusals.
#[test]
fn m109_bytecode_on_equals_off() {
    // f(a): g = a + 1 (SetVariable from a kept scope), out += o.x (GetVariable chain), out += r2.x (register
    // pattern), recursion while a < 3 (re-entered kept scope = fresh scope), SetTarget2 "" and back, return g.
    let recurse = cat(&[push(&[P::R(1), P::I(1)]), op(ADD2), push(&[P::I(1), P::S("f")]), op(CALLFN), op(POP)]);
    let f_body = cat(&[
        push(&[P::S("g"), P::R(1), P::I(1)]), op(ADD2), op(SETVAR),
        append(cat(&[push(&[P::S("o")]), op(GETVAR), push(&[P::S("x")]), op(GETMEM)])),
        push(&[P::S("o")]), op(GETVAR), rec(0x87, &[2]), op(POP),
        append(push(&[P::R(2), P::C(2)]).into_iter().chain(op(GETMEM)).collect()),
        push(&[P::S("")]), op(SETTARGET2),
        push(&[P::R(1), P::I(3)]), op(LESS2), op(NOT), jump_if(recurse.len() as i16),
        recurse.clone(),
        push(&[P::S("g")]), op(GETVAR), op(RET),
    ]);
    // k(): DefineLocal z (touches its local scope: kept scope retired), returns z + typeof leftover
    let k_body = cat(&[
        push(&[P::S("z"), P::S("zz")]), op(DEFLOCAL),
        push(&[P::S("z")]), op(GETVAR), op(RET),
    ]);
    // h(): reads w (undefined the first time: must not see k's local), sets w through SetVariable
    let h_body = cat(&[
        push(&[P::S("z")]), op(GETVAR), push(&[P::S("w"), P::I(7)]), op(SETVAR), op(RET),
    ]);
    let code = cat(&[
        pool(&["out", "o", "x"]),
        push(&[P::S("out"), P::S("")]), op(SETVAR),
        push(&[P::S("o"), P::S("x"), P::I(5), P::I(1)]), op(INITOBJ), op(SETVAR),
        func2("f", &[(1, "a")], 3, SUPPRESS, &f_body),
        func2("k", &[], 1, SUPPRESS, &k_body),
        func2("h", &[], 1, SUPPRESS, &h_body),
        append(cat(&[push(&[P::I(0), P::I(1), P::S("f")]), op(CALLFN)])),
        append(cat(&[push(&[P::I(0), P::I(1), P::S("f")]), op(CALLFN)])),
        append(cat(&[push(&[P::I(0), P::S("k")]), op(CALLFN)])),
        append(cat(&[push(&[P::I(0), P::S("k")]), op(CALLFN)])),
        append(cat(&[push(&[P::I(0), P::S("h")]), op(CALLFN)])),
        append(cat(&[push(&[P::I(0), P::S("h")]), op(CALLFN)])),
        // members through constant-pool names (tags 8): o.x, a missing member, a member of undefined, _root._x
        append(cat(&[push(&[P::C(1)]), op(GETVAR), push(&[P::C(2)]), op(GETMEM)])),
        append(cat(&[push(&[P::S("o")]), op(GETVAR), push(&[P::S("nope")]), op(GETMEM)])),
        append(cat(&[push(&[P::S("undef")]), op(GETVAR), push(&[P::S("x")]), op(GETMEM)])),
        append(cat(&[push(&[P::S("_root")]), op(GETVAR), push(&[P::S("_x")]), op(GETMEM)])),
        // o.x = 9 then method call on o (CallMethod with an undefined method), then o.x again via the chain
        push(&[P::S("o")]), op(GETVAR), push(&[P::S("x"), P::I(9)]), op(SETMEM),
        append(cat(&[push(&[P::I(0), P::S("o")]), op(GETVAR), push(&[P::S("m")]), op(CALLMETH)])),
        append(cat(&[push(&[P::S("o")]), op(GETVAR), push(&[P::S("x")]), op(GETMEM)])),
    ]);
    let (d, on) = compare("kept scopes + fused pushes", &code, &["out", "g", "w"]);
    println!("m109 test script result: {on:?}");
    for (i, n) in m9::NAMES.iter().enumerate() { if d[i] != 0 { println!("  {n}: {}", d[i]); } }
    assert!(on[0].contains("zz,zz,") && on[2] == "7" && on[1] == "4", "script result {on:?}");
    assert!(d[m9::KEPT] > 0, "kept scopes used: {:?}", d[m9::KEPT]);
    assert!(d[m9::BUSY] > 0, "recursion used fresh scopes");
    assert!(d[m9::FUSED] > 0 && d[m9::FUSED_VAR] > 0 && d[m9::FUSED_CHAIN] > 0, "fused paths ran: {} {} {}", d[m9::FUSED], d[m9::FUSED_VAR], d[m9::FUSED_CHAIN]);

    // A Push (register, name) that is the LAST action of a function body followed in memory by a GetMember byte:
    // the GetMember is outside the body and must not run (implicit return).
    let tail_body = cat(&[push(&[P::R(1), P::S("x")])]);
    let code2 = cat(&[
        push(&[P::S("out"), P::S("")]), op(SETVAR),
        push(&[P::S("o"), P::S("x"), P::I(5), P::I(1)]), op(INITOBJ), op(SETVAR),
        func2("t", &[(1, "a")], 2, SUPPRESS, &tail_body),
        op(GETMEM), op(POP), // reached normally only after the function definition: pops nothing harmful
        append(cat(&[push(&[P::S("o")]), op(GETVAR), push(&[P::I(1), P::S("t")]), op(CALLFN)])),
    ]);
    compare("push at the end of a body", &code2, &["out"]);

    // Jumps into the second action of a fusable pair and SetVariable of a name the kept scope never has.
    // j = o.x where the If jumps over `Push r2, "y"` straight onto the GetMember of that fusable pair.
    let skipped = push(&[P::R(2), P::S("y")]);
    let code3 = cat(&[
        push(&[P::S("out"), P::S("")]), op(SETVAR),
        push(&[P::S("o"), P::S("x"), P::I(5), P::I(1)]), op(INITOBJ), op(SETVAR),
        push(&[P::S("j"), P::S("o")]), op(GETVAR), push(&[P::S("x")]),
        push(&[P::B(true)]), jump_if(skipped.len() as i16), skipped,
        op(GETMEM), op(SETVAR),
        append(cat(&[push(&[P::S("o")]), op(GETVAR), push(&[P::S("x")]), op(GETMEM)])),
    ]);
    let (_, r3) = compare("jump inside a pattern", &code3, &["out", "j"]);
    assert_eq!(r3[1], "5", "{r3:?}");

    // Functions whose flags define `arguments` and `super` as locals (flags 0): read arguments.length and typeof super,
    // overwrite the `arguments` local, keep the arguments object (esc), and run as a function and as a method.
    let a_body = cat(&[
        append(cat(&[push(&[P::S("arguments")]), op(GETVAR), push(&[P::S("length")]), op(GETMEM)])),
        append(cat(&[push(&[P::S("super")]), op(GETVAR), op(0x44)])), // TypeOf
        push(&[P::S("esc"), P::S("arguments")]), op(GETVAR), op(SETVAR),
        push(&[P::S("arguments"), P::I(5)]), op(SETVAR),
        append(cat(&[push(&[P::S("arguments")]), op(GETVAR)])),
    ]);
    let code4 = cat(&[
        push(&[P::S("out"), P::S("")]), op(SETVAR),
        func2("a", &[(1, "p")], 2, 0, &a_body),
        push(&[P::S("o"), P::S("m")]), push(&[P::S("a")]), op(GETVAR), push(&[P::I(1)]), op(INITOBJ), op(SETVAR),
        push(&[P::I(7), P::I(1), P::S("a")]), op(CALLFN), op(POP),
        push(&[P::I(8), P::I(9), P::I(2), P::S("a")]), op(CALLFN), op(POP),
        push(&[P::I(0), P::S("o")]), op(GETVAR), push(&[P::S("m")]), op(CALLMETH), op(POP),
        push(&[P::I(3), P::I(1), P::S("a")]), op(CALLFN), op(POP),
        append(cat(&[push(&[P::S("esc")]), op(GETVAR), push(&[P::S("length")]), op(GETMEM)])),
        append(cat(&[push(&[P::S("arguments")]), op(GETVAR)])),
    ]);
    let (d4, r4) = compare("arguments/super locals", &code4, &["out"]);
    println!("m109 locals test: {r4:?}");
    assert_eq!(r4[0], "1,object,5,2,object,5,0,object,5,1,object,5,1,undefined,", "{r4:?}");
    assert!(d4[m9::LOCALS_RESET] >= 4, "locals reset {}", d4[m9::LOCALS_RESET]);
}

#[test]
fn m109_scan_accepts_only_safe_ops() {
    use super::function::wiiflash_m109_test_scan as scan;
    // SetVariable, SetTarget, SetTarget2 accepted only by the M109 scan
    assert_eq!(scan(&[0x1d], false), Some(0x1d));
    assert_eq!(scan(&[0x1d], true), None);
    assert_eq!(scan(&[0x20], true), None);
    assert_eq!(scan(&rec(0x8b, b"a\0"), true), None);
    // capture / local-writing ops stay refused
    for op in [0x3c, 0x41, 0x94, 0x8f, 0x3a, 0x3b, 0x9e] {
        assert_eq!(scan(&[op, 0, 0], true), Some(op), "{op:#x}");
    }
    assert_eq!(scan(&rec(0x8e, &[0; 8]), true), Some(0x8e));
    assert_eq!(scan(&rec(0x9b, &[0; 4]), true), Some(0x9b));
    // a record cut short
    assert_eq!(scan(&[0x96, 9], true), Some(0xff));
}

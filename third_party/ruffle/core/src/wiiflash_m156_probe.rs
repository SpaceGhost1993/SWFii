//! WiiFlash Mission 156 (gameplay test framework, PC harness only, not compiled for the Wii): read-only look at AVM2
//! objects through declared slots. Runs no ActionScript (no getters), changes nothing.
//! Paths: TAB-separated; first the class ("pkg::Name"), then slot names of its class object / instances, or "#N" for an
//! element of an Array or Vector ("#" = its length).
use crate::avm2::property::Property;
use crate::avm2::{Object, TObject, Value};
use crate::context::UpdateContext;
use std::collections::{HashSet, VecDeque};

fn slots<'gc>(o: Object<'gc>) -> Vec<(String, Value<'gc>)> {
    let mut v = Vec::new();
    for (n, _, p) in o.vtable().resolved_traits().iter() {
        if let Property::Slot { slot_id } | Property::ConstSlot { slot_id } = p {
            v.push((n.to_string(), o.base().get_slot(slot_id)));
        }
    }
    v
}
fn items<'gc>(o: Object<'gc>, max: usize) -> Option<(usize, Vec<Value<'gc>>)> {
    if let Some(s) = o.as_vector_storage() {
        return Some((s.length(), s.iter().take(max).collect()));
    }
    let a = o.as_array_storage()?;
    Some((a.length(), (0..a.length().min(max)).map(|i| a.get(i).unwrap_or(Value::Undefined)).collect()))
}
fn cname(o: Object<'_>) -> String {
    let n = o.instance_class().name();
    let ns = n.namespace().as_uri_opt().map(|s| s.to_string()).unwrap_or_default();
    format!("{ns}::{}", n.local_name())
}
fn show(v: Value<'_>) -> String {
    match v {
        Value::Undefined => "undefined".into(),
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Integer(n) => n.to_string(),
        Value::String(s) => format!("\"{}\"", s.to_string().chars().take(80).collect::<String>()),
        Value::Object(o) => match items(o, 0) {
            Some((n, _)) => format!("<{} len {n}>", cname(o)),
            None => format!("<{}>", cname(o)),
        },
    }
}
fn roots<'gc>(ctx: &mut UpdateContext<'gc>) -> Vec<(String, Object<'gc>)> {
    let Some(root) = ctx.stage.root_clip() else { return Vec::new() };
    use crate::display_object::TDisplayObject;
    let d = ctx.library.library_for_movie_mut(root.movie()).avm2_domain();
    let mut v = Vec::new();
    for (n, ns, c) in d.classes().iter() {
        if let Some(co) = c.class_object() {
            let u = ns.as_uri_opt().map(|s| s.to_string()).unwrap_or_default();
            v.push((format!("{u}::{n}"), co.into()));
        }
    }
    v
}
fn walk<'gc>(ctx: &mut UpdateContext<'gc>, path: &str) -> Option<Value<'gc>> {
    let mut it = path.split('\t');
    let c = it.next()?;
    let mut v = Value::Object(roots(ctx).into_iter().find(|r| r.0 == c)?.1);
    for s in it {
        let Value::Object(o) = v else { return None };
        v = if s == "#" {
            Value::Integer(items(o, 0)?.0 as i32)
        } else if let Some(i) = s.strip_prefix('#').and_then(|i| i.parse::<usize>().ok()) {
            *items(o, i + 1)?.1.get(i)?
        } else {
            slots(o).into_iter().find(|x| x.0 == s)?.1
        };
    }
    Some(v)
}
/// One value per '|'-free path in `paths` (separated by U+001F).
pub fn get(ctx: &mut UpdateContext<'_>, paths: &str) -> Vec<String> {
    paths.split('\u{1f}').map(|p| walk(ctx, p).map(show).unwrap_or_else(|| "-".into())).collect()
}
/// Every slot (or the first 40 elements) of the object at `path`.
pub fn obj(ctx: &mut UpdateContext<'_>, path: &str) -> Vec<String> {
    let Some(Value::Object(o)) = walk(ctx, path) else { return vec!["-".into()] };
    let mut r = vec![show(Value::Object(o))];
    if let Some((_, e)) = items(o, 40) {
        r.extend(e.into_iter().enumerate().map(|(i, v)| format!("#{i} = {}", show(v))));
    }
    r.extend(slots(o).into_iter().map(|(n, v)| format!("{n} = {}", show(v))));
    r
}
/// Shortest slot paths to objects whose class name contains `pat` (at most 12).
pub fn find(ctx: &mut UpdateContext<'_>, pat: &str) -> Vec<String> {
    let (mut seen, mut q, mut r) = (HashSet::new(), VecDeque::new(), Vec::new());
    for (n, o) in roots(ctx) {
        q.push_back((n, o));
    }
    while let Some((p, o)) = q.pop_front() {
        if !seen.insert(o.as_ptr() as usize) || seen.len() > 400_000 {
            continue;
        }
        if cname(o).contains(pat) {
            r.push(format!("{} @ {p}", cname(o)));
            if r.len() >= 12 {
                break;
            }
        }
        for (n, v) in slots(o) {
            if let Value::Object(c) = v {
                q.push_back((format!("{p}\t{n}"), c));
            }
        }
        if let Some((_, e)) = items(o, 64) {
            for (i, v) in e.into_iter().enumerate() {
                if let Value::Object(c) = v {
                    q.push_back((format!("{p}\t#{i}"), c));
                }
            }
        }
    }
    r
}

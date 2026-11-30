//! Allocation-free decode of canonical, short AVM1 Push records. The original
//! reader handles everything else, including malformed lengths/unknown types.
//! Decode the WHOLE payload before executing anything, as the original does.
use swf::avm1::types::Value;
pub const CAP: usize = 8;
pub struct InlinePush<'a> { pub values: [Value<'a>; CAP], pub len: usize, pub consumed: usize }
/// WiiFlash Mission 66: the same acceptance rules as `decode` (opcode, declared length, at most CAP values, known
/// types, complete payloads) without building the value array. Returns the record size (3 + declared length).
#[inline(always)]
pub fn scan(input: &[u8]) -> Option<usize> {
    if input.first()!=Some(&0x96) { return None; }
    let len=u16::from_le_bytes(input.get(1..3)?.try_into().ok()?) as usize;
    let body=input.get(3..3+len)?;
    let (mut pos,mut n)=(0,0);
    while pos<body.len() {
        if n==CAP { return None; }
        let tag=body[pos];pos+=1;
        let size=match tag {0=>body[pos..].iter().position(|v| *v==0)?+1,
            1|7=>4,2|3=>0,4|5|8=>1,6=>8,9=>2,_=>return None};
        body.get(pos..pos+size)?;
        n+=1;pos+=size;
    }
    Some(len+3)
}
pub fn decode(input: &[u8]) -> Option<InlinePush<'_>> {
    if input.first()!=Some(&0x96) { return None; }
    let len=u16::from_le_bytes(input.get(1..3)?.try_into().ok()?) as usize;
    let body=input.get(3..3+len)?;
    let mut values=std::array::from_fn(|_| Value::Undefined);
    let (mut pos,mut n)=(0,0);
    while pos<body.len() {
        if n==CAP { return None; }
        let tag=body[pos];pos+=1;
        let size=match tag {0=>body[pos..].iter().position(|v| *v==0)?+1,
            1|7=>4,2|3=>0,4|5|8=>1,6=>8,9=>2,_=>return None};
        let b=body.get(pos..pos+size)?;
        values[n]=match tag {
            0=>Value::Str(swf::SwfStr::from_bytes(&b[..size-1])),
            1=>Value::Float(f32::from_bits(u32::from_le_bytes(b.try_into().ok()?))),
            2=>Value::Null,3=>Value::Undefined,4=>Value::Register(b[0]),5=>Value::Bool(b[0]!=0),
            6=>Value::Double(f64::from_bits(u64::from_le_bytes(b.try_into().ok()?).rotate_left(32))),
            7=>Value::Int(i32::from_le_bytes(b.try_into().ok()?)),
            8=>Value::ConstantPool(b[0] as u16),9=>Value::ConstantPool(u16::from_le_bytes(b.try_into().ok()?)),
            _=>unreachable!(),
        };
        n+=1;pos+=size;
    }
    Some(InlinePush { values,len:n,consumed:len+3 })
}

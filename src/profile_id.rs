//! Content identity: standard SHA-256, computed once per SWF load, not per frame.
//! Mission 34: incremental (`Sha256::update`), so the streamed loader hashes the file as it reads it. `sha256(data)`
//! gives exactly the same value as before (tests below, including split points at every offset of a block).
const K:[u32;64]=[0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2];

pub struct Sha256 { h:[u32;8], buf:[u8;64], used:usize, total:u64 }

impl Default for Sha256 { fn default()->Self { Self::new() } }

impl Sha256 {
    pub fn new()->Self { Sha256{h:[0x6a09e667,0xbb67ae85,0x3c6ef372,0xa54ff53a,0x510e527f,0x9b05688c,0x1f83d9ab,0x5be0cd19],buf:[0;64],used:0,total:0} }
    fn block(h:&mut [u32;8],bytes:&[u8;64]) {
        let mut w=[0u32;64];for i in 0..16 {w[i]=u32::from_be_bytes(bytes[i*4..i*4+4].try_into().unwrap());}for i in 16..64 {let a=w[i-15];let b=w[i-2];w[i]=w[i-16].wrapping_add(a.rotate_right(7)^a.rotate_right(18)^(a>>3)).wrapping_add(w[i-7]).wrapping_add(b.rotate_right(17)^b.rotate_right(19)^(b>>10));}
        let [mut a,mut b,mut c,mut d,mut e,mut f,mut g,mut z]=*h;
        for i in 0..64 {let t=z.wrapping_add(e.rotate_right(6)^e.rotate_right(11)^e.rotate_right(25)).wrapping_add((e&f)^(!e&g)).wrapping_add(K[i]).wrapping_add(w[i]);let u=(a.rotate_right(2)^a.rotate_right(13)^a.rotate_right(22)).wrapping_add((a&b)^(a&c)^(b&c));z=g;g=f;f=e;e=d.wrapping_add(t);d=c;c=b;b=a;a=t.wrapping_add(u);}
        for (dst,x) in h.iter_mut().zip([a,b,c,d,e,f,g,z]){*dst=dst.wrapping_add(x);}
    }
    pub fn update(&mut self,mut data:&[u8]) {
        self.total+=data.len() as u64;
        if self.used>0 {
            let n=(64-self.used).min(data.len());
            self.buf[self.used..self.used+n].copy_from_slice(&data[..n]);self.used+=n;data=&data[n..];
            if self.used<64 {return;}
            let b=self.buf;Self::block(&mut self.h,&b);self.used=0;
        }
        while data.len()>=64 {Self::block(&mut self.h,data[..64].try_into().unwrap());data=&data[64..];}
        self.buf[..data.len()].copy_from_slice(data);self.used=data.len();
    }
    pub fn finish(mut self)->String {
        let bits=self.total.wrapping_mul(8);
        let mut pad=[0u8;72];pad[0]=0x80;
        let n=if self.used<56 {56-self.used} else {120-self.used};
        let total=self.total;self.update(&pad[..n]);self.total=total;
        self.buf[56..].copy_from_slice(&bits.to_be_bytes());let b=self.buf;Self::block(&mut self.h,&b);
        self.h.iter().map(|x|format!("{x:08x}")).collect()
    }
}

pub fn sha256(data:&[u8])->String { let mut s=Sha256::new();s.update(data);s.finish() }

#[cfg(test)]mod tests {use super::*;
    #[test]fn standard_vectors(){assert_eq!(sha256(b""),"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");assert_eq!(sha256(b"abc"),"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");assert_eq!(sha256(&vec![b'a';1_000_000]),"cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");assert_ne!(sha256(b"game1"),sha256(b"game2"));
        assert_eq!(sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),"248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");}
    /// Mission 34: any split into pieces gives the same hash as one call, for every length around the padding edges.
    #[test]fn incremental_equals_one_shot(){
        let data:Vec<u8>=(0..1000u32).map(|i|(i*131%251) as u8).collect();
        for len in [0usize,1,55,56,57,63,64,65,119,120,127,128,129,500,1000] {
            let want=sha256(&data[..len]);
            for split in 0..=len.min(130) {let mut s=Sha256::new();s.update(&data[..split]);s.update(&data[split..len]);assert_eq!(s.finish(),want,"len {len} split {split}");}
            let mut s=Sha256::new();for c in data[..len].chunks(7) {s.update(c);}assert_eq!(s.finish(),want);
        }
    }
}

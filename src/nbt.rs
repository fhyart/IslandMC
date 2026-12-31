//! NBT: ровно столько, сколько нужно для servers.dat и level.dat. Строки держим байтами, чтобы ничего не испортить при записи.
use std::io::{Read, Write};

#[derive(Clone, Debug, PartialEq)]
pub enum Tag {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Bytes(Vec<u8>),
    Str(Vec<u8>),
    List(u8, Vec<Tag>),
    Map(Vec<(Vec<u8>, Tag)>),
    Ints(Vec<i32>),
    Longs(Vec<i64>),
}
use Tag::*;

struct Rd<'a>(&'a [u8]);
impl Rd<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let r = self.0.get(..n)?;
        self.0 = &self.0[n..];
        Some(r)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn i32(&mut self) -> Option<i32> {
        self.take(4).map(|b| i32::from_be_bytes(b.try_into().unwrap()))
    }
    fn i64(&mut self) -> Option<i64> {
        self.take(8).map(|b| i64::from_be_bytes(b.try_into().unwrap()))
    }
    fn str(&mut self) -> Option<Vec<u8>> {
        let n = u16::from_be_bytes(self.take(2)?.try_into().unwrap());
        self.take(n as usize).map(<[u8]>::to_vec)
    }
    fn len(&mut self) -> Option<usize> {
        self.i32().map(|n| n.max(0) as usize)
    }
    fn tag(&mut self, t: u8, deep: u8) -> Option<Tag> {
        if deep > 60 {
            return None;
        }
        Some(match t {
            1 => Byte(self.u8()? as i8),
            2 => Short(i16::from_be_bytes(self.take(2)?.try_into().unwrap())),
            3 => Int(self.i32()?),
            4 => Long(self.i64()?),
            5 => Float(f32::from_bits(self.i32()? as u32)),
            6 => Double(f64::from_bits(self.i64()? as u64)),
            7 => { let n = self.len()?; Bytes(self.take(n)?.to_vec()) }
            8 => Str(self.str()?),
            9 => {
                let (k, n) = (self.u8()?, self.len()?);
                if n > 0 && k == 0 {
                    return None;
                }
                List(k, (0..n).map(|_| self.tag(k, deep + 1)).collect::<Option<_>>()?)
            }
            10 => {
                let mut m = vec![];
                loop {
                    let k = self.u8()?;
                    if k == 0 {
                        return Some(Map(m));
                    }
                    let n = self.str()?;
                    m.push((n, self.tag(k, deep + 1)?));
                }
            }
            11 => { let n = self.len()?; Ints((0..n).map(|_| self.i32()).collect::<Option<_>>()?) }
            12 => { let n = self.len()?; Longs((0..n).map(|_| self.i64()).collect::<Option<_>>()?) }
            _ => return None,
        })
    }
}

fn put_str(o: &mut Vec<u8>, s: &[u8]) {
    let s = &s[..s.len().min(65535)];
    o.extend((s.len() as u16).to_be_bytes());
    o.extend(s);
}
impl Tag {
    fn id(&self) -> u8 {
        match self { Byte(_) => 1, Short(_) => 2, Int(_) => 3, Long(_) => 4, Float(_) => 5, Double(_) => 6, Bytes(_) => 7, Str(_) => 8, List(..) => 9, Map(_) => 10, Ints(_) => 11, Longs(_) => 12 }
    }
    fn put(&self, o: &mut Vec<u8>) {
        match self {
            Byte(v) => o.push(*v as u8),
            Short(v) => o.extend(v.to_be_bytes()),
            Int(v) => o.extend(v.to_be_bytes()),
            Long(v) => o.extend(v.to_be_bytes()),
            Float(v) => o.extend(v.to_be_bytes()),
            Double(v) => o.extend(v.to_be_bytes()),
            Bytes(v) => { o.extend((v.len() as i32).to_be_bytes()); o.extend(v) }
            Str(v) => put_str(o, v),
            List(k, v) => { o.push(if v.is_empty() { *k } else { v[0].id() }); o.extend((v.len() as i32).to_be_bytes()); v.iter().for_each(|x| x.put(o)) }
            Map(m) => { for (k, v) in m { o.push(v.id()); put_str(o, k); v.put(o) } o.push(0) }
            Ints(v) => { o.extend((v.len() as i32).to_be_bytes()); v.iter().for_each(|x| o.extend(x.to_be_bytes())) }
            Longs(v) => { o.extend((v.len() as i32).to_be_bytes()); v.iter().for_each(|x| o.extend(x.to_be_bytes())) }
        }
    }
    pub fn at(&self, k: &str) -> Option<&Tag> {
        match self { Map(m) => m.iter().find(|x| x.0 == k.as_bytes()).map(|x| &x.1), _ => None }
    }
    pub fn at_mut(&mut self, k: &str) -> Option<&mut Tag> {
        match self { Map(m) => m.iter_mut().find(|x| x.0 == k.as_bytes()).map(|x| &mut x.1), _ => None }
    }
    pub fn set(&mut self, k: &str, v: Tag) {
        if let Some(x) = self.at_mut(k) {
            *x = v;
        } else if let Map(m) = self {
            m.push((k.as_bytes().to_vec(), v));
        }
    }
    pub fn drop_key(&mut self, k: &str) {
        if let Map(m) = self {
            m.retain(|x| x.0 != k.as_bytes());
        }
    }
    pub fn text(&self) -> String {
        match self { Str(s) => String::from_utf8_lossy(s).into_owned(), _ => String::new() }
    }
    pub fn num(&self) -> i64 {
        match self { Byte(v) => *v as i64, Short(v) => *v as i64, Int(v) => *v as i64, Long(v) => *v, _ => 0 }
    }
}
pub fn s(v: &str) -> Tag {
    Str(v.as_bytes().to_vec())
}

pub fn read(b: &[u8]) -> Option<Tag> {
    let mut un = vec![];
    let b = if b.starts_with(&[0x1f, 0x8b]) {
        flate2::read::GzDecoder::new(b).take(64 << 20).read_to_end(&mut un).ok()?;
        &un[..]
    } else {
        b
    };
    let mut r = Rd(b);
    if r.u8()? != 10 {
        return None;
    }
    r.str()?;
    r.tag(10, 0)
}
pub fn write(t: &Tag, gz: bool) -> Vec<u8> {
    let mut o = vec![10, 0, 0];
    t.put(&mut o);
    if !gz {
        return o;
    }
    let mut e = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
    let _ = e.write_all(&o);
    e.finish().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn there_and_back() {
        let t = Map(vec![(b"a".to_vec(), s("Мир")), (b"l".to_vec(), List(10, vec![Map(vec![(b"n".to_vec(), Long(-5))])])), (b"e".to_vec(), List(0, vec![])), (b"i".to_vec(), Ints(vec![1, -2])), (b"d".to_vec(), Double(1.5))]);
        for gz in [false, true] {
            assert_eq!(read(&write(&t, gz)), Some(t.clone()));
        }
        assert_eq!(read(&write(&t, false)[..20]), None);
    }
}

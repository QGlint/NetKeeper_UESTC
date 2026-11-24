// SRun protocol adapted from AutoLoginUESTC and BIT-srun-login-script.
use base64::{Engine, alphabet::Alphabet, engine::general_purpose};
use hmac::{Hmac, Mac};
use md5::Md5;
use serde::Serialize;
use sha1::{Digest, Sha1};

pub const CALLBACK: &str = "netkeeper";
const N: &str = "200";
const VTYPE: &str = "1";
const ENC: &str = "srun_bx1";

#[derive(Serialize)]
struct Info<'a> {
    username: &'a str,
    password: &'a str,
    ip: &'a str,
    acid: &'a str,
    enc_ver: &'a str,
}

#[derive(Serialize)]
pub struct LoginQuery<'a> {
    callback: &'static str,
    action: &'static str,
    username: &'a str,
    password: String,
    ac_id: &'a str,
    ip: &'a str,
    chksum: String,
    info: String,
    n: &'static str,
    #[serde(rename = "type")]
    vtype: &'static str,
    os: &'static str,
    name: &'static str,
    double_stack: u8,
}

impl<'a> LoginQuery<'a> {
    pub fn new(
        username: &'a str,
        password: &str,
        ip: &'a str,
        ac_id: &'a str,
        token: &str,
    ) -> Self {
        let serialized = serde_json::to_string(&Info {
            username,
            password,
            ip,
            acid: ac_id,
            enc_ver: ENC,
        })
        .expect("all Info fields are strings");
        let alphabet =
            Alphabet::new("LVoJPiCN2R8G90yg+hmFHuacZ1OWMnrsSTXkYpUq/3dlbfKwv6xztjI7DeBE45QA")
                .expect("SRun alphabet");
        let encoded = general_purpose::GeneralPurpose::new(&alphabet, general_purpose::PAD)
            .encode(xencode(&serialized, token));
        let info = format!("{{SRBX1}}{encoded}");

        let mut hmac = Hmac::<Md5>::new_from_slice(token.as_bytes()).expect("HMAC accepts any key");
        hmac.update(password.as_bytes());
        let md5 = format!("{:x}", hmac.finalize().into_bytes());
        let mut sha1 = Sha1::new();
        for value in [username, &md5, ac_id, ip, N, VTYPE, &info] {
            sha1.update(token);
            sha1.update(value);
        }

        // These values identify the desktop web flow used by the original client.
        Self {
            callback: CALLBACK,
            action: "login",
            username,
            password: format!("{{MD5}}{md5}"),
            ac_id,
            ip,
            chksum: format!("{:x}", sha1.finalize()),
            info,
            n: N,
            vtype: VTYPE,
            os: "Windows 10",
            name: "Windows",
            double_stack: 0,
        }
    }
}

fn words(input: &str) -> Vec<u32> {
    // The browser protocol uses JavaScript string code units.
    let units: Vec<_> = input.encode_utf16().collect();
    units
        .chunks(4)
        .map(|chunk| {
            chunk.iter().enumerate().fold(0, |word, (index, unit)| {
                word | (u32::from(*unit) << (8 * index))
            })
        })
        .collect()
}

fn xencode(message: &str, key: &str) -> Vec<u8> {
    let mut data = words(message);
    data.push(message.encode_utf16().count() as u32);
    let mut key = words(key);
    key.resize(4, 0);

    let mut z = *data.last().expect("message length word");
    let mut sum = 0_u32;
    for _ in 0..6 + 52 / data.len() {
        sum = sum.wrapping_add(0x9e3779b9);
        let e = ((sum >> 2) & 3) as usize;
        for index in 0..data.len() {
            let y = data[(index + 1) % data.len()];
            let mixed = ((z >> 5) ^ (y << 2))
                .wrapping_add(((y >> 3) ^ (z << 4)) ^ (sum ^ y))
                .wrapping_add(key[(index & 3) ^ e] ^ z);
            data[index] = data[index].wrapping_add(mixed);
            z = data[index];
        }
    }

    data.into_iter().flat_map(u32::to_le_bytes).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_python_srun_reference() {
        let login = LoginQuery::new(
            "example@dx-uestc",
            "p@ss123",
            "192.0.2.15",
            "1",
            "0123456789abcdef0123456789abcdef",
        );
        assert_eq!(login.password, "{MD5}0f6f4922615a39e6d3924178856f12d7");
        assert_eq!(
            login.info,
            "{SRBX1}V60Ap7UqWeZ5kLEqeLEhTcNGB6wdEGrhE0suHG7sB8QuHbCt+hQ1vHRvNINjZPMN7BteHm1oNo09WB6U/zJpylqqtdvAO1RytJeCGkQNCUzNLpaNXHd5fAKmkgAXBc0jm2OcS4ALzTMBNb9m"
        );
        assert_eq!(login.chksum, "28c0c32393f510b6c30e34bd408b114fc92f2f5d");
    }
}

use aes_gcm::{
    Aes256Gcm, Key, Nonce,
    aead::{Aead, KeyInit},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use hmac::{Hmac, Mac};
use rand::Rng;

#[derive(Clone)]
pub struct Crypto {
    key: [u8; 32],
}

impl Crypto {
    pub fn new(key: [u8; 32]) -> Self {
        Self { key }
    }

    pub fn account_name_lookup(&self, name: &str) -> String {
        let mut mac = <Hmac<sha2::Sha256> as hmac::KeyInit>::new_from_slice(&self.key).expect("valid HMAC key");
        mac.update(b"TailscaleRelay Apple Account lookup\0");
        mac.update(name.as_bytes());
        hex::encode(mac.finalize().into_bytes())
    }

    pub fn account_name_prefix(&self, name: &str) -> String {
        format!("enc:{}:", self.account_name_lookup(name))
    }

    pub fn protect_account_name(&self, name: &str) -> String {
        let prefix = self.account_name_prefix(name);
        format!("{prefix}{}", STANDARD.encode(self.encrypt(name.as_bytes())))
    }

    pub fn open_account_name(&self, name: &str) -> anyhow::Result<String> {
        let Some(encoded) = name.strip_prefix("enc:") else {
            return Ok(name.to_owned());
        };
        let (_, ciphertext) = encoded.split_once(':')
            .ok_or_else(|| anyhow::anyhow!("Invalid saved Apple Account name"))?;
        let plaintext = self.decrypt(&STANDARD.decode(ciphertext)?)
            .map_err(|_| anyhow::anyhow!("Could not decrypt the saved Apple Account name"))?;
        Ok(String::from_utf8(plaintext)?)
    }

    pub fn encrypt(&self, plaintext: &[u8]) -> Vec<u8> {
        let key = Key::<Aes256Gcm>::from_slice(&self.key);
        let cipher = Aes256Gcm::new(key);

        let nonce_bytes: [u8; 12] = rand::thread_rng().gen();
        let nonce = Nonce::from_slice(&nonce_bytes);

        let ciphertext = cipher
            .encrypt(nonce, plaintext)
            .expect("encryption failure");

        let mut out = Vec::with_capacity(12 + ciphertext.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ciphertext);
        out
    }

    pub fn decrypt(&self, data: &[u8]) -> Result<Vec<u8>, aes_gcm::Error> {
        if data.len() < 12 {
            return Err(aes_gcm::Error);
        }
        let (nonce_bytes, ciphertext) = data.split_at(12);
        let key = Key::<Aes256Gcm>::from_slice(&self.key);
        let cipher = Aes256Gcm::new(key);
        let nonce = Nonce::from_slice(nonce_bytes);
        cipher.decrypt(nonce, ciphertext)
    }
}

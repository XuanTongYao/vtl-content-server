use crate::manifest::hash;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use p521::{
    PublicKey,
    ecdsa::{
        DerSignature, Signature, SigningKey, VerifyingKey,
        signature::{
            Signer, Verifier,
            hazmat::{PrehashSigner, PrehashVerifier},
        },
    },
    pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePublicKey},
};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

fn private_key(dir: &Path) -> Result<SigningKey> {
    let path = dir.join("private.pem");
    let pem = fs::read_to_string(&path).with_context(|| path.display().to_string())?;
    SigningKey::from_pkcs8_pem(&pem)
        .map_err(|_| anyhow::anyhow!("invalid PKCS#8 P-521 key: {}", path.display()))
}

pub struct FileSigner(SigningKey);

impl FileSigner {
    pub fn load(dir: &Path) -> Result<Self> {
        let key = private_key(dir)?;
        let product = ProductKey::load(dir)?;
        ensure!(
            key.verifying_key() == &product.public,
            "private.pem and public.pem must match"
        );
        Ok(Self(key))
    }

    pub fn sign(&self, digest: &[u8]) -> Result<Vec<u8>> {
        // The chunker already hashed the exact bytes being published.
        ensure!(digest.len() == 64, "expected a SHA-512 digest");
        let signature: DerSignature = self
            .0
            .sign_prehash(digest)
            .map_err(|_| anyhow::anyhow!("P-521 file signing failed"))?;
        self.0
            .verifying_key()
            .verify_prehash(digest, &signature)
            .map_err(|_| anyhow::anyhow!("file signature verification failed"))?;
        Ok(signature.as_bytes().to_vec())
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Jws {
    pub protected: String,
    pub payload: String,
    pub signature: String,
}

pub struct ProductKey {
    public: VerifyingKey,
    header: String,
}

impl ProductKey {
    pub fn load(dir: &Path) -> Result<Self> {
        let path = dir.join("public.pem");
        let public = PublicKey::from_public_key_pem(
            &fs::read_to_string(&path).with_context(|| path.display().to_string())?,
        )
        .map_err(|e| anyhow::anyhow!("invalid SPKI P-521 public key: {e}"))?;
        let der = public
            .to_public_key_der()
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let kid = hash(der.as_bytes());
        let header = B64.encode(serde_json::to_vec(
            &serde_json::json!({"alg":"ES512","kid":kid}),
        )?);
        let public = VerifyingKey::from_affine(*public.as_affine())
            .map_err(|_| anyhow::anyhow!("invalid point"))?;
        Ok(Self { public, header })
    }

    pub fn verify(&self, jws: &Jws) -> Result<Vec<u8>> {
        ensure!(
            jws.protected == self.header,
            "unexpected ES512 header or public key"
        );
        let input = format!("{}.{}", jws.protected, jws.payload);
        let sig = Signature::from_slice(&B64.decode(&jws.signature)?)
            .map_err(|_| anyhow::anyhow!("invalid P1363 signature"))?;
        self.public
            .verify(input.as_bytes(), &sig)
            .map_err(|_| anyhow::anyhow!("ES512 verification failed"))?;
        Ok(B64.decode(&jws.payload)?)
    }

    pub fn sign<'a>(
        &self,
        dir: &Path,
        bytes: &[u8],
        previous: impl Iterator<Item = &'a Jws>,
    ) -> Result<Jws> {
        let payload = B64.encode(bytes);
        for old in previous {
            if old.payload == payload && self.verify(old).is_ok() {
                return Ok(old.clone());
            }
        }
        let key = private_key(dir)?;
        let input = format!("{}.{payload}", self.header);
        let signature: Signature = key
            .try_sign(input.as_bytes())
            .map_err(|_| anyhow::anyhow!("P-521 signing failed"))?;
        let result = Jws {
            protected: self.header.clone(),
            payload,
            signature: B64.encode(signature.to_bytes()),
        };
        self.verify(&result)
            .context("private.pem and public.pem must match")?;
        Ok(result)
    }
}

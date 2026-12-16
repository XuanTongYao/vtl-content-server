use crate::manifest::hash;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use p521::{
    PublicKey, SecretKey,
    ecdsa::{
        Signature, SigningKey, VerifyingKey,
        signature::{Signer, Verifier},
    },
};
use pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePublicKey};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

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
        let path = dir.join("private.pem");
        let pem = fs::read_to_string(&path).with_context(|| path.display().to_string())?;
        let secret = SecretKey::from_pkcs8_pem(&pem)
            .map_err(|_| anyhow::anyhow!("invalid PKCS#8 P-521 key"))?;
        let key = SigningKey::from_bytes(&secret.to_bytes())
            .map_err(|_| anyhow::anyhow!("invalid secret key"))?;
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

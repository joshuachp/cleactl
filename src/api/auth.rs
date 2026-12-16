//! Keypair generation, PEM parsing, public key extraction, and Astarte JWT signing/decoding.

use std::collections::HashMap;
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

use aws_lc_rs::encoding::{AsDer, EcPrivateKeyRfc5915Der, PublicKeyX509Der};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::KeyPair as RsaKeyPair;
use aws_lc_rs::signature::{
    ECDSA_P256_SHA256_FIXED_SIGNING, ECDSA_P384_SHA384_FIXED_SIGNING,
    ECDSA_P521_SHA512_FIXED_SIGNING, EcdsaKeyPair, KeyPair,
};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use eyre::{Context, eyre};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde::{Deserialize, Serialize};

/// Astarte API services that accept JWT claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AstarteService {
    Housekeeping,
    RealmManagement,
    Pairing,
    AppEngine,
    Channels,
    Flow,
}

impl AstarteService {
    /// Returns all Astarte services.
    pub const ALL: &'static [Self] = &[
        Self::AppEngine,
        Self::Channels,
        Self::Flow,
        Self::Housekeeping,
        Self::Pairing,
        Self::RealmManagement,
    ];

    /// Returns all realm-scoped Astarte services (`all-realm-apis`).
    pub const ALL_REALM_APIS: &'static [Self] = &[
        Self::AppEngine,
        Self::Channels,
        Self::Flow,
        Self::Pairing,
        Self::RealmManagement,
    ];

    /// Default full-access claims for this service.
    pub fn default_claims(self) -> Vec<String> {
        match self {
            Self::Channels => vec!["JOIN::.*".to_string(), "WATCH::.*".to_string()],
            _ => vec![".*::.*".to_string()],
        }
    }

    /// Canonical CLI name of the service.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Housekeeping => "housekeeping",
            Self::RealmManagement => "realm-management",
            Self::Pairing => "pairing",
            Self::AppEngine => "appengine",
            Self::Channels => "channels",
            Self::Flow => "flow",
        }
    }
}

impl FromStr for AstarteService {
    type Err = eyre::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "housekeeping" => Ok(Self::Housekeeping),
            "realm-management" => Ok(Self::RealmManagement),
            "pairing" => Ok(Self::Pairing),
            "appengine" => Ok(Self::AppEngine),
            "channels" => Ok(Self::Channels),
            "flow" => Ok(Self::Flow),
            _ => Err(eyre!(
                "invalid type '{s}'. Valid types are: housekeeping, realm-management, pairing, appengine, channels, flow"
            )),
        }
    }
}

/// JWT claims structure used by Astarte services.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AstarteClaims {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a_aea: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a_rma: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a_ha: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a_pa: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a_ch: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a_f: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exp: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iat: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nbf: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iss: Option<String>,
}

impl AstarteClaims {
    /// Returns the claim list for `service`, if present.
    pub fn claims_for(&self, service: AstarteService) -> Option<&[String]> {
        match service {
            AstarteService::AppEngine => self.a_aea.as_deref(),
            AstarteService::RealmManagement => self.a_rma.as_deref(),
            AstarteService::Housekeeping => self.a_ha.as_deref(),
            AstarteService::Pairing => self.a_pa.as_deref(),
            AstarteService::Channels => self.a_ch.as_deref(),
            AstarteService::Flow => self.a_f.as_deref(),
        }
    }

    /// Sets the claim list for `service`.
    pub fn set_claims(&mut self, service: AstarteService, claims: Vec<String>) {
        match service {
            AstarteService::AppEngine => self.a_aea = Some(claims),
            AstarteService::RealmManagement => self.a_rma = Some(claims),
            AstarteService::Housekeeping => self.a_ha = Some(claims),
            AstarteService::Pairing => self.a_pa = Some(claims),
            AstarteService::Channels => self.a_ch = Some(claims),
            AstarteService::Flow => self.a_f = Some(claims),
        }
    }
}

/// Generates a new ECDSA P-256 keypair, returning `(private_pem, public_pem)`.
///
/// The private key uses SEC1 `"EC PRIVATE KEY"` PEM (compatible with `astartectl` / `openssl`)
/// and the public key uses X.509 SPKI `"PUBLIC KEY"` PEM.
pub fn generate_ecdsa_p256_keypair() -> eyre::Result<(String, String)> {
    let key_pair = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_FIXED_SIGNING)
        .map_err(|_| eyre!("failed to generate ECDSA P-256 keypair"))?;

    let priv_der: EcPrivateKeyRfc5915Der<'static> = key_pair
        .private_key()
        .as_der()
        .map_err(|_| eyre!("failed to serialize private key to RFC 5915 DER"))?;
    let pub_der: PublicKeyX509Der<'static> = key_pair
        .public_key()
        .as_der()
        .map_err(|_| eyre!("failed to serialize public key to SPKI DER"))?;

    let priv_pem = pem::encode(&pem::Pem::new("EC PRIVATE KEY", priv_der.as_ref().to_vec()));
    let pub_pem = pem::encode(&pem::Pem::new("PUBLIC KEY", pub_der.as_ref().to_vec()));

    Ok((priv_pem, pub_pem))
}

/// Extracts an X.509 SPKI `"PUBLIC KEY"` PEM from an RSA or EC private key PEM.
pub fn extract_public_key_pem(private_key_pem: &[u8]) -> eyre::Result<String> {
    let parsed = pem::parse(private_key_pem).wrap_err("failed to parse private key PEM")?;
    let der = parsed.contents();

    let pub_der: PublicKeyX509Der<'static> = match parsed.tag() {
        "RSA PRIVATE KEY" => {
            let rsa = RsaKeyPair::from_der(der).map_err(|_| eyre!("invalid PKCS#1 RSA key"))?;
            rsa.public_key()
                .as_der()
                .map_err(|_| eyre!("failed to encode RSA public key"))?
        }
        "EC PRIVATE KEY" => {
            let ec = parse_ec_keypair_any_curve(der)?;
            ec.public_key()
                .as_der()
                .map_err(|_| eyre!("failed to encode EC public key"))?
        }
        "PRIVATE KEY" => {
            if let Ok(ec) = parse_ec_keypair_any_curve(der) {
                ec.public_key()
                    .as_der()
                    .map_err(|_| eyre!("failed to encode EC public key"))?
            } else {
                let rsa =
                    RsaKeyPair::from_pkcs8(der).map_err(|_| eyre!("invalid PKCS#8 private key"))?;
                rsa.public_key()
                    .as_der()
                    .map_err(|_| eyre!("failed to encode RSA public key"))?
            }
        }
        other => {
            return Err(eyre!("unsupported PEM private key block '{other}'"));
        }
    };

    Ok(pem::encode(&pem::Pem::new(
        "PUBLIC KEY",
        pub_der.as_ref().to_vec(),
    )))
}

fn parse_ec_keypair_any_curve(der: &[u8]) -> eyre::Result<EcdsaKeyPair> {
    if let Ok(kp) = EcdsaKeyPair::from_private_key_der(&ECDSA_P256_SHA256_FIXED_SIGNING, der) {
        return Ok(kp);
    }
    if let Ok(kp) = EcdsaKeyPair::from_private_key_der(&ECDSA_P384_SHA384_FIXED_SIGNING, der) {
        return Ok(kp);
    }
    if let Ok(kp) = EcdsaKeyPair::from_private_key_der(&ECDSA_P521_SHA512_FIXED_SIGNING, der) {
        return Ok(kp);
    }
    Err(eyre!(
        "unsupported or invalid EC private key (expected P-256, P-384, or P-521)"
    ))
}

/// Generates a signed Astarte JWT from a PEM-encoded RSA or EC private key.
///
/// If `expiry_secs > 0`, `exp` is set to `iat + expiry_secs`; if `<= 0`, `exp` is omitted.
pub fn generate_jwt(
    private_key_pem: &[u8],
    services_and_claims: &HashMap<AstarteService, Vec<String>>,
    expiry_secs: i64,
) -> eyre::Result<String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .wrap_err("system clock before UNIX epoch")?
        .as_secs() as i64;

    let mut claims = AstarteClaims {
        iat: Some(now),
        exp: if expiry_secs > 0 {
            Some(now + expiry_secs)
        } else {
            None
        },
        ..AstarteClaims::default()
    };

    for (&service, custom_claims) in services_and_claims {
        let effective = if custom_claims.is_empty() {
            service.default_claims()
        } else {
            custom_claims.clone()
        };
        claims.set_claims(service, effective);
    }

    sign_claims_with_pem(private_key_pem, &claims)
}

/// Generates a full-access Astarte JWT covering all 6 services (used by API clients).
pub fn generate_full_access_jwt(private_key_pem: &[u8], expiry_secs: i64) -> eyre::Result<String> {
    let mut map = HashMap::new();
    for &svc in AstarteService::ALL {
        map.insert(svc, svc.default_claims());
    }
    generate_jwt(private_key_pem, &map, expiry_secs)
}

fn sign_claims_with_pem(private_key_pem: &[u8], claims: &AstarteClaims) -> eyre::Result<String> {
    let parsed = pem::parse(private_key_pem).wrap_err("failed to parse private key PEM")?;
    let der = parsed.contents();

    match parsed.tag() {
        "RSA PRIVATE KEY" => {
            let key = EncodingKey::from_rsa_pem(private_key_pem)
                .wrap_err("failed to load RSA private key")?;
            jsonwebtoken::encode(&Header::new(Algorithm::RS256), claims, &key)
                .wrap_err("failed to sign RS256 JWT")
        }
        "EC PRIVATE KEY" => sign_ec_der_with_claims(der, claims),
        "PRIVATE KEY" => {
            if let Ok(res) = sign_ec_der_with_claims(der, claims) {
                return Ok(res);
            }
            let key = EncodingKey::from_rsa_pem(private_key_pem)
                .wrap_err("failed to load PKCS#8 private key")?;
            jsonwebtoken::encode(&Header::new(Algorithm::RS256), claims, &key)
                .wrap_err("failed to sign RS256 JWT")
        }
        other => Err(eyre!("unsupported PEM private key block '{other}'")),
    }
}

fn sign_ec_der_with_claims(der: &[u8], claims: &AstarteClaims) -> eyre::Result<String> {
    if let Ok(kp) = EcdsaKeyPair::from_private_key_der(&ECDSA_P256_SHA256_FIXED_SIGNING, der) {
        let pkcs8 = kp
            .to_pkcs8v1()
            .map_err(|_| eyre!("failed to convert P-256 key to PKCS#8"))?;
        let key = EncodingKey::from_ec_der(pkcs8.as_ref());
        return jsonwebtoken::encode(&Header::new(Algorithm::ES256), claims, &key)
            .wrap_err("failed to sign ES256 JWT");
    }
    if let Ok(kp) = EcdsaKeyPair::from_private_key_der(&ECDSA_P384_SHA384_FIXED_SIGNING, der) {
        let pkcs8 = kp
            .to_pkcs8v1()
            .map_err(|_| eyre!("failed to convert P-384 key to PKCS#8"))?;
        let key = EncodingKey::from_ec_der(pkcs8.as_ref());
        return jsonwebtoken::encode(&Header::new(Algorithm::ES384), claims, &key)
            .wrap_err("failed to sign ES384 JWT");
    }
    if let Ok(kp) = EcdsaKeyPair::from_private_key_der(&ECDSA_P521_SHA512_FIXED_SIGNING, der) {
        return sign_es512_jwt(&kp, claims);
    }
    Err(eyre!(
        "not a supported ECDSA private key (P-256/P-384/P-521)"
    ))
}

#[derive(Serialize)]
struct Es512Header<'a> {
    alg: &'a str,
    typ: &'a str,
}

fn sign_es512_jwt(kp: &EcdsaKeyPair, claims: &AstarteClaims) -> eyre::Result<String> {
    let header_json = serde_json::to_vec(&Es512Header {
        alg: "ES512",
        typ: "JWT",
    })?;
    let claims_json = serde_json::to_vec(claims)?;
    let signing_input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header_json),
        URL_SAFE_NO_PAD.encode(claims_json)
    );
    let rng = SystemRandom::new();
    let sig = kp
        .sign(&rng, signing_input.as_bytes())
        .map_err(|_| eyre!("failed to sign ES512 JWT"))?;
    Ok(format!(
        "{signing_input}.{}",
        URL_SAFE_NO_PAD.encode(sig.as_ref())
    ))
}

/// Decodes the claims payload of a JWT without signature verification (matching `auth.GetJWTAstarteClaims`).
pub fn decode_jwt_claims_unverified(token: &str) -> eyre::Result<AstarteClaims> {
    let mut parts = token.split('.');
    let _header = parts.next().ok_or_else(|| eyre!("malformed JWT"))?;
    let payload = parts
        .next()
        .ok_or_else(|| eyre!("malformed JWT: missing payload"))?;
    let _sig = parts
        .next()
        .ok_or_else(|| eyre!("malformed JWT: missing signature"))?;
    if parts.next().is_some() {
        return Err(eyre!("malformed JWT: unexpected extra segments"));
    }

    let decoded = URL_SAFE_NO_PAD
        .decode(payload)
        .wrap_err("failed to base64url-decode JWT payload")?;
    serde_json::from_slice(&decoded).wrap_err("failed to parse JWT claims JSON")
}

/// Checks if a JWT has a non-empty claim array for `service`.
pub fn is_jwt_valid_for_service(token: &str, service: AstarteService) -> eyre::Result<bool> {
    let claims = decode_jwt_claims_unverified(token)?;
    Ok(claims
        .claims_for(service)
        .is_some_and(|list| !list.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_p256_keygen_extract_and_jwt_roundtrip() {
        let (priv_pem, pub_pem) = generate_ecdsa_p256_keypair().unwrap();
        assert!(priv_pem.contains("BEGIN EC PRIVATE KEY"));
        assert!(pub_pem.contains("BEGIN PUBLIC KEY"));
        assert_eq!(
            extract_public_key_pem(priv_pem.as_bytes()).unwrap(),
            pub_pem
        );

        let mut map = HashMap::new();
        map.insert(AstarteService::AppEngine, vec!["GET::.*".into()]);
        map.insert(AstarteService::Pairing, vec![]);
        let jwt = generate_jwt(priv_pem.as_bytes(), &map, 3600).unwrap();

        let decoded = decode_jwt_claims_unverified(&jwt).unwrap();
        assert_eq!(decoded.a_aea.as_deref(), Some(&["GET::.*".to_string()][..]));
        assert_eq!(decoded.a_pa.as_deref(), Some(&[".*::.*".to_string()][..]));
        assert!(decoded.exp.is_some());
        assert!(is_jwt_valid_for_service(&jwt, AstarteService::AppEngine).unwrap());
        assert!(!is_jwt_valid_for_service(&jwt, AstarteService::RealmManagement).unwrap());
    }

    #[test]
    fn test_p384_and_p521_and_rsa_jwt() {
        // P-384
        let kp384 = EcdsaKeyPair::generate(&ECDSA_P384_SHA384_FIXED_SIGNING).unwrap();
        let pem384 = pem::encode(&pem::Pem::new(
            "EC PRIVATE KEY",
            kp384.private_key().as_der().unwrap().as_ref().to_vec(),
        ));
        let jwt384 = generate_full_access_jwt(pem384.as_bytes(), 60).unwrap();
        assert!(is_jwt_valid_for_service(&jwt384, AstarteService::Housekeeping).unwrap());

        // P-521
        let kp521 = EcdsaKeyPair::generate(&ECDSA_P521_SHA512_FIXED_SIGNING).unwrap();
        let pem521 = pem::encode(&pem::Pem::new(
            "EC PRIVATE KEY",
            kp521.private_key().as_der().unwrap().as_ref().to_vec(),
        ));
        let jwt521 = generate_full_access_jwt(pem521.as_bytes(), 0).unwrap();
        let claims521 = decode_jwt_claims_unverified(&jwt521).unwrap();
        assert!(claims521.exp.is_none());
        assert!(is_jwt_valid_for_service(&jwt521, AstarteService::RealmManagement).unwrap());

        // RSA 2048 PKCS#8
        let rsa = RsaKeyPair::generate(aws_lc_rs::rsa::KeySize::Rsa2048).unwrap();
        let rsa_pem = pem::encode(&pem::Pem::new(
            "PRIVATE KEY",
            AsDer::<aws_lc_rs::encoding::Pkcs8V1Der<'static>>::as_der(&rsa)
                .unwrap()
                .as_ref()
                .to_vec(),
        ));
        let pub_pem = extract_public_key_pem(rsa_pem.as_bytes()).unwrap();
        assert!(pub_pem.contains("BEGIN PUBLIC KEY"));
        let jwt_rsa = generate_full_access_jwt(rsa_pem.as_bytes(), 60).unwrap();
        assert!(is_jwt_valid_for_service(&jwt_rsa, AstarteService::Pairing).unwrap());
    }

    #[test]
    fn test_astarte_service_from_str_all_valid_and_invalid() {
        for &svc in AstarteService::ALL {
            assert_eq!(AstarteService::from_str(svc.as_str()).unwrap(), svc);
        }

        for invalid in ["invalid", "all-realm-apis"] {
            let err = AstarteService::from_str(invalid).unwrap_err().to_string();
            assert!(err.contains("flow"), "expected 'flow' in error: {err}");
            for &svc in AstarteService::ALL {
                assert!(
                    err.contains(svc.as_str()),
                    "expected '{}' in error: {err}",
                    svc.as_str()
                );
            }
        }
    }

    #[test]
    fn test_all_realm_apis_constant() {
        assert_eq!(AstarteService::ALL_REALM_APIS.len(), 5);
        for svc in [
            AstarteService::AppEngine,
            AstarteService::Channels,
            AstarteService::Flow,
            AstarteService::Pairing,
            AstarteService::RealmManagement,
        ] {
            assert!(AstarteService::ALL_REALM_APIS.contains(&svc));
        }
        assert!(!AstarteService::ALL_REALM_APIS.contains(&AstarteService::Housekeeping));
    }
}

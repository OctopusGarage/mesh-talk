//! Authenticator setup and private policy publication shared by native hosts.
use super::{AccountAccessSnapshot, AccountLogin, AccountSecurityPolicy, LoginError, Zeroizing};

/// Change only the account security policy in the verified login. Issuing a
/// security update does not grant consent to a fresh full content sync.
pub fn prepare_security_update(
    snapshot: &AccountAccessSnapshot,
    security: AccountSecurityPolicy,
) -> Result<Option<Zeroizing<Vec<u8>>>, LoginError> {
    security
        .validate()
        .map_err(|e| LoginError::Validation(e.into()))?;
    let mut value = AccountLogin::decode(snapshot)?;
    if let Some(previous) = &value.security {
        if previous.generation > security.generation {
            return Err(LoginError::Authorization("Newer account policy".into()));
        }
        if previous.generation == security.generation {
            if previous != &security {
                return Err(LoginError::Authorization(
                    "Conflicting account policy".into(),
                ));
            }
            return Ok(None);
        }
    }
    value.security = Some(security);
    value.sync_all = false;
    Ok(Some(Zeroizing::new(serde_json::to_vec(&value).map_err(
        |_| LoginError::Internal("Could not encode account security".into()),
    )?)))
}

/// Unpadded Base32 for manual entry in an authenticator.
pub fn authenticator_seed(bytes: &[u8]) -> String {
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = String::new();
    let mut bits = 0u32;
    let mut count = 0;
    for byte in bytes {
        bits = (bits << 8) | u32::from(*byte);
        count += 8;
        while count >= 5 {
            count -= 5;
            out.push(alphabet[((bits >> count) & 31) as usize] as char);
        }
    }
    if count > 0 {
        out.push(alphabet[((bits << (5 - count)) & 31) as usize] as char);
    }
    out
}

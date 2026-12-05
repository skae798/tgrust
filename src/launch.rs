//! Shared startup policy and application credentials, preserving legacy precedence.
use crate::model::AccountProfile;
use anyhow::{Context, Result, ensure};

pub fn parse_api_id(value: &str) -> Result<i32> {
    let id: i32 = value.parse().context("API ID должен быть целым числом")?;
    ensure!(id > 0, "API ID должен быть положительным");
    Ok(id)
}

pub fn validate_hash(hash: &str) -> Result<()> {
    ensure!(
        hash.len() == 32 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "API hash должен содержать 32 шестнадцатеричных символа"
    );
    Ok(())
}

pub fn next_profile(api_id: i32, profiles: &[AccountProfile]) -> Result<AccountProfile> {
    if !profiles.iter().any(|profile| profile.api_id == api_id) {
        return Ok(AccountProfile::legacy(api_id));
    }
    for number in 2..=profiles.len().saturating_add(2) {
        let candidate = AccountProfile::named(api_id, &format!("account-{number}"))?;
        if !profiles.contains(&candidate) {
            return Ok(candidate);
        }
    }
    anyhow::bail!("Не удалось выбрать локальный номер аккаунта")
}

pub fn application_credentials() -> Result<Option<(i32, String)>> {
    let environment = (
        std::env::var("TGRUST_API_ID").ok(),
        std::env::var("TGRUST_API_HASH").ok(),
    );
    match environment {
        (Some(id), Some(hash)) => return checked_credentials(&id, hash).map(Some),
        (None, None) => {}
        _ => anyhow::bail!("Укажите TGRUST_API_ID и TGRUST_API_HASH вместе"),
    }
    if let Some((id, hash)) = crate::storage::application_credentials()? {
        return checked_credentials(&id.to_string(), hash).map(Some);
    }
    match (
        option_env!("TGRUST_BUILD_API_ID"),
        option_env!("TGRUST_BUILD_API_HASH"),
    ) {
        (Some(id), Some(hash)) => checked_credentials(id, hash.to_owned()).map(Some),
        (None, None) => Ok(None),
        _ => anyhow::bail!("В сборке нужна пара ключей приложения Telegram"),
    }
}

fn checked_credentials(id: &str, hash: String) -> Result<(i32, String)> {
    let id = parse_api_id(id)?;
    validate_hash(&hash)?;
    Ok((id, hash))
}

/// An existing single account is restored even when no API hash is supplied.
pub fn automatic_account(profiles: &[AccountProfile]) -> Option<&AccountProfile> {
    match profiles {
        [only] => Some(only),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restoration_needs_no_credentials_and_multiple_accounts_require_selection() {
        assert!(automatic_account(&[]).is_none());
        let accounts = vec![AccountProfile::legacy(123)];
        assert_eq!(automatic_account(&accounts).unwrap().key(), "123");
        let next = next_profile(123, &accounts).unwrap();
        assert_eq!(next.key(), "123-account-2");
        assert!(automatic_account(&[accounts[0].clone(), next]).is_none());
    }
}

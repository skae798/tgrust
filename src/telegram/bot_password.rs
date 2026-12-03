use std::sync::{Arc, LazyLock};

use anyhow::{Context, Result, bail, ensure};
use num_bigint::BigUint;
use tokio::sync::Semaphore;

use super::{Telegram, enums, types};
use crate::model::{BotCallbackAnswer, BotCallbackRequest, BotPasswordHint, CloudPassword};

// One CPU job, no queued submissions. The permit belongs to the physical job:
// cancelling its async caller must not admit another job while it still runs.
static WORKERS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(1)));

async fn blocking<T: Send + 'static>(
    workers: Arc<Semaphore>,
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let permit = workers
        .try_acquire_owned()
        .context("Дождитесь завершения текущей проверки пароля")?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .map_err(|_| anyhow::anyhow!("Не удалось вычислить подтверждение пароля"))?
}

struct Parameters {
    salt1: Vec<u8>,
    salt2: Vec<u8>,
    p: Vec<u8>,
    g: i32,
    b: Vec<u8>,
    id: i64,
}

impl Parameters {
    fn read(info: &types::account::Password) -> Result<Self> {
        ensure!(info.has_password, "Облачный пароль Telegram не настроен");
        let Some(enums::PasswordKdfAlgo::Sha256Sha256Pbkdf2Hmacsha512iter100000Sha256ModPow(
            algorithm,
        )) = &info.current_algo
        else {
            bail!("Алгоритм облачного пароля пока не поддерживается")
        };
        let parameters = Self {
            salt1: algorithm.salt1.clone(),
            salt2: algorithm.salt2.clone(),
            p: algorithm.p.clone(),
            g: algorithm.g,
            b: info
                .srp_b
                .clone()
                .context("Параметры проверки пароля недоступны")?,
            id: info.srp_id.context("Проверка пароля недоступна")?,
        };
        parameters.validate_shape()?;
        Ok(parameters)
    }

    fn validate_shape(&self) -> Result<()> {
        ensure!(
            (2..=7).contains(&self.g)
                && self.p.len() == 256
                && self.p[0] & 0x80 != 0
                && self.p[255] & 1 == 1
                && !self.b.is_empty()
                && self.b.len() <= 256,
            "Некорректные параметры проверки пароля"
        );
        let b = BigUint::from_bytes_be(&self.b);
        ensure!(
            b != BigUint::default() && b < BigUint::from_bytes_be(&self.p),
            "Некорректный ответ сервера для проверки пароля"
        );
        Ok(())
    }

    fn proof(self, password: CloudPassword) -> Result<enums::InputCheckPasswordSrp> {
        self.validate_shape()?;
        ensure!(!password.bytes().is_empty(), "Введите облачный пароль");
        let mut nonce = vec![0; 256];
        getrandom::fill(&mut nonce)
            .map_err(|_| anyhow::anyhow!("Генератор случайных чисел недоступен"))?;
        ensure!(
            nonce.iter().any(|byte| *byte != 0),
            "Не удалось создать проверку пароля"
        );
        ensure!(
            grammers_crypto::two_factor_auth::check_p_and_g(&self.p, &self.g),
            "Некорректная группа проверки пароля"
        );
        let (m1, a) = grammers_crypto::two_factor_auth::calculate_2fa(
            &self.salt1,
            &self.salt2,
            &self.p,
            &self.g,
            self.b,
            nonce,
            password.bytes(),
        );
        let public = BigUint::from_bytes_be(&a);
        ensure!(
            public != BigUint::default() && public < BigUint::from_bytes_be(&self.p),
            "Не удалось создать подтверждение пароля"
        );
        Ok(types::InputCheckPasswordSrp {
            srp_id: self.id,
            a: a.to_vec(),
            m1: m1.to_vec(),
        }
        .into())
    }
}

impl Telegram {
    pub async fn bot_callback_password_hint(
        &self,
        request: &BotCallbackRequest,
    ) -> Result<BotPasswordHint> {
        self.bot_callback_source(request, true).await?;
        let enums::account::Password::Password(info) = self
            .client
            .invoke(&grammers_client::tl::functions::account::GetPassword {})
            .await?;
        Parameters::read(&info)?;
        Ok(BotPasswordHint { hint: info.hint })
    }

    pub async fn bot_callback_with_password(
        &self,
        request: BotCallbackRequest,
        password: CloudPassword,
    ) -> Result<BotCallbackAnswer> {
        self.bot_callback_source(&request, true).await?;
        // Fetch a fresh challenge after the user finishes typing. No plaintext
        // password enters an RPC or a retained UI/request snapshot.
        let enums::account::Password::Password(info) = self
            .client
            .invoke(&grammers_client::tl::functions::account::GetPassword {})
            .await?;
        let parameters = Parameters::read(&info)?;
        let proof = blocking(WORKERS.clone(), move || parameters.proof(password)).await?;
        let (peer, data) = self.bot_callback_source(&request, true).await?;
        let result = self
            .client
            .invoke(&callback_request(&request, peer.into(), data, proof))
            .await;
        let answer = match result {
            Ok(enums::messages::BotCallbackAnswer::Answer(answer)) => answer,
            Err(error) if error.is("PASSWORD_HASH_INVALID") => bail!("Неверный облачный пароль"),
            Err(error) if error.is("SRP_ID_INVALID") => {
                bail!("Проверка пароля истекла. Нажмите кнопку снова")
            }
            Err(error) if error.is("PASSWORD_MISSING") => {
                bail!("Облачный пароль Telegram не настроен")
            }
            Err(error) => return Err(error.into()),
        };
        Ok(BotCallbackAnswer {
            message: answer.message,
            alert: answer.alert,
            url: answer.url,
        })
    }
}

fn callback_request(
    request: &BotCallbackRequest,
    peer: enums::InputPeer,
    data: Vec<u8>,
    proof: enums::InputCheckPasswordSrp,
) -> grammers_client::tl::functions::messages::GetBotCallbackAnswer {
    grammers_client::tl::functions::messages::GetBotCallbackAnswer {
        game: false,
        peer,
        msg_id: request.message,
        data: Some(data),
        password: Some(proof),
    }
}

#[cfg(test)]
mod tests;

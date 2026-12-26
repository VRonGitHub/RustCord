//! A request Discord may answer with a captcha: it is shown, and the same
//! request goes again with your answer (once).

use crate::app::{CaptchaPrompt, RustCord};
use crate::backend::Command;
use crate::captcha_view::Challenge;
use reqwest::Method;
use serde_json::Value;

#[derive(Clone)]
pub struct ApiCall {
    pub tag: String,
    pub method: Method,
    pub path: String,
    pub body: Value,
    /// Its `X-Context-Properties`, if Discord's client sends any.
    pub context: Option<Value>,
    /// A captcha has been solved for it: another one is a refusal.
    solved: bool,
}

impl ApiCall {
    pub fn post(tag: impl Into<String>, path: impl Into<String>, body: Value) -> Self {
        Self { tag: tag.into(), method: Method::POST, path: path.into(), body, context: None, solved: false }
    }

    /// The captcha this refusal asks for, if it may still be asked.
    fn challenge(&self, error: &str) -> Option<Challenge> {
        Challenge::from_error(error).filter(|_| !self.solved)
    }
}

impl RustCord {
    pub(crate) fn call(&mut self, call: &ApiCall) {
        match &call.context {
            Some(context) => self.api_context(&call.tag, call.method.clone(), call.path.clone(), Some(call.body.clone()), context.clone()),
            None => self.api(&call.tag, call.method.clone(), call.path.clone(), Some(call.body.clone())),
        }
    }

    /// The call's answer, once (every frame); `None` while it is on its way or
    /// its captcha is up.
    pub(crate) fn call_answer(&mut self, call: &mut ApiCall) -> Option<Result<Value, String>> {
        if let Some(challenge) = self.api_result(&call.tag)?.as_ref().err().and_then(|e| call.challenge(e)) {
            // (One captcha at a time: this one waits for the other.)
            if self.captcha.is_none() {
                self.api_results.remove(&call.tag);
                call.solved = true;
                // (Without the query: an app's own secrets can be in it.)
                log::info!("captcha: Discord wants one for {}", call.path.split('?').next().unwrap_or_default());
                self.captcha = Some(CaptchaPrompt { msg: Default::default(), friend: None, friend_stranger: false, friend_name: None, server: None, profile_save: false, gift: None, api: Some(Box::new(call.clone())), challenge, view: None, rect: None, error: None });
            }
            return None;
        }
        self.api_take(&call.tag)
    }

    pub(crate) fn call_solved(&mut self, call: ApiCall, captcha: discord::model::CaptchaAnswer) {
        self.api_results.remove(&call.tag);
        self.api_pending.insert(call.tag.clone());
        self.backend.send(Command::ApiSolved { tag: call.tag, method: call.method, path: call.path, body: call.body, headers: call.context.iter().map(discord::http::context_json).collect(), captcha });
    }

    /// You closed the captcha: the request is off, and says so.
    pub(crate) fn call_cancelled(&mut self, call: &ApiCall) {
        self.api_results.insert(call.tag.clone(), Err(crate::i18n::tr("The captcha was closed, so nothing was sent.").to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_captcha_is_asked_for_once_per_call() {
        let error = r#"Discord returned 400: {"captcha_key":["x"],"captcha_sitekey":"k","captcha_service":"hcaptcha"}"#;
        let mut call = ApiCall::post("t", "/quests/1/claim-reward", Value::Null);
        assert!(call.challenge(error).is_some());
        call.solved = true;
        assert!(call.challenge(error).is_none());
    }
}

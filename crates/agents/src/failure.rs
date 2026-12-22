use agents_contract::FailureCause;

pub(crate) fn from_message(message: &str, signs_in: bool) -> Option<FailureCause> {
    let text = message.to_lowercase();
    let says = |phrases: &[&str]| phrases.iter().any(|phrase| text.contains(phrase));
    let api_key = says(&[
        "invalid api key",
        "incorrect api key",
        "invalid_api_key",
        "x-api-key",
    ]);
    if signs_in
        && !api_key
        && says(&[
            "please run /login",
            "oauth token has expired",
            "authentication_error",
            "\"httpstatuscode\":401",
            "401 unauthorized",
            "\"unauthorized\"",
            "sign in again",
            "signing in again",
            "log in again",
            "not logged in",
            "authentication required",
        ])
    {
        Some(FailureCause::SignIn)
    } else if says(&[
        "credit balance is too low",
        "insufficient_quota",
        "insufficient credits",
        "insufficient balance",
    ]) {
        Some(FailureCause::Credits)
    } else if says(&[
        "usagelimitexceeded",
        "hit your usage limit",
        "hit your session limit",
        "usage limit reached",
    ]) {
        Some(FailureCause::UsageLimit)
    } else if says(&[
        "named models unavailable",
        "zcode turn failed: 1113",
        "issue with the selected model",
        "model_not_found",
        "model is not supported",
        "does not have access to model",
    ]) {
        Some(FailureCause::ModelUnavailable)
    } else if says(&[
        "prompt is too long",
        "context_length_exceeded",
        "contextwindowexceeded",
        "maximum context length",
    ]) {
        Some(FailureCause::ContextFull)
    } else if says(&[
        "overloaded_error",
        "serveroverloaded",
        "server is overloaded",
        "currently overloaded",
        "ratelimitexceeded",
        "rate_limit_error",
        "too many requests",
    ]) {
        Some(FailureCause::Overloaded)
    } else if says(&[
        "connection to the api was lost",
        "responsestreamdisconnected",
        "httpconnectionfailed",
        "econnreset",
        "etimedout",
        "enotfound",
        "eai_again",
        "socket hang up",
        "typeerror: fetch failed",
    ]) {
        Some(FailureCause::Network)
    } else {
        None
    }
}

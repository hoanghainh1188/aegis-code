//! What every forge client sends and reads (#870): an answer is read up
//! to a bound, never whole into memory, and a request the forge turned
//! away for now (429, 502, 503, 504) is sent once more, after the wait
//! its `Retry-After` asks for.

use std::collections::VecDeque;
use std::time::Duration;

use reqwest::header::{HeaderMap, RETRY_AFTER};
use reqwest::{Method, RequestBuilder, Response};

/// Bytes of an answer read; past this a JSON answer is an error, a log
/// keeps its end.
pub(crate) const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;

/// The longest `Retry-After` waited for; a forge that asks for more is
/// not asked again, and its answer stands.
pub(crate) const MAX_RETRY_WAIT: Duration = Duration::from_secs(30);

/// The wait before the second try when the forge does not say.
const DEFAULT_RETRY_WAIT: Duration = Duration::from_secs(1);

/// How much of an answer is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keep {
    /// All of it, or [`Failed::TooLarge`] past [`MAX_ANSWER_BYTES`].
    Whole,
    /// Its last [`MAX_ANSWER_BYTES`]: a job's log, of which only the end
    /// is read.
    Tail,
}

/// An answer of a forge, whatever its status.
#[derive(Debug)]
pub(crate) struct Answer {
    pub status: u16,
    pub headers: HeaderMap,
    pub text: String,
}

#[derive(Debug)]
pub(crate) enum Failed {
    /// No answer, or its body broke off.
    Unreached(reqwest::Error),
    /// An answer longer than [`MAX_ANSWER_BYTES`], with its status.
    TooLarge { status: u16 },
}

impl Failed {
    /// The error of a forge whose own error is `forge(status, message)`;
    /// `status` 0 when there was no answer.
    pub(crate) fn into_forge(
        self,
        forge: impl FnOnce(u16, String) -> crate::PrError,
    ) -> crate::PrError {
        match self {
            Self::Unreached(e) => forge(0, e.without_url().to_string()),
            Self::TooLarge { status } => {
                forge(status, format!("an answer over {MAX_ANSWER_BYTES} bytes"))
            }
        }
    }
}

/// Sends `request` and reads its answer as `keep` says. A 429, or a 502,
/// 503 or 504 to a request that may be repeated, is tried once more.
pub(crate) async fn exchange(request: RequestBuilder, keep: Keep) -> Result<Answer, Failed> {
    let (client, request) = request.build_split();
    let request = request.map_err(Failed::Unreached)?;
    let again = request.try_clone();
    let method = request.method().clone();
    let mut response = client.execute(request).await.map_err(Failed::Unreached)?;
    if let Some(again) = again
        && let Some(wait) = retry_wait(&method, &response)
    {
        tokio::time::sleep(wait).await;
        response = client.execute(again).await.map_err(Failed::Unreached)?;
    }
    read(response, keep).await
}

/// How long to wait before asking again, when the answer says to.
fn retry_wait(method: &Method, response: &Response) -> Option<Duration> {
    let status = response.status().as_u16();
    // A POST the forge may have carried out before a gateway failed is
    // not sent twice; a 429 was not carried out at all.
    let again = status == 429 || ((502..=504).contains(&status) && method.is_idempotent());
    if !again {
        return None;
    }
    let asked = response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(Duration::from_secs);
    match asked {
        Some(wait) if wait > MAX_RETRY_WAIT => None,
        Some(wait) => Some(wait),
        None => Some(DEFAULT_RETRY_WAIT),
    }
}

async fn read(mut response: Response, keep: Keep) -> Result<Answer, Failed> {
    let status = response.status().as_u16();
    let headers = std::mem::take(response.headers_mut());
    let mut bytes: VecDeque<u8> = VecDeque::new();
    while let Some(chunk) = response.chunk().await.map_err(Failed::Unreached)? {
        bytes.extend(chunk.iter());
        if bytes.len() > MAX_ANSWER_BYTES {
            match keep {
                Keep::Whole => return Err(Failed::TooLarge { status }),
                Keep::Tail => drop(bytes.drain(..bytes.len() - MAX_ANSWER_BYTES)),
            }
        }
    }
    let text = String::from_utf8_lossy(bytes.make_contiguous()).into_owned();
    Ok(Answer {
        status,
        headers,
        text,
    })
}

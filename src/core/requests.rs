//! A request's state, in the one documented form every host preset prints,
//! and which of a branch's requests is the one git-paw follows.

use serde::{Deserialize, Serialize};

use crate::ports::Sha;

/// A request's state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Open.
    #[default]
    Open,
    /// Merged, by any merge method.
    Merged,
    /// Closed without merging.
    Closed,
}

/// One request, as `[land] state` prints it. Only `state` is required.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// Open, merged or closed.
    pub state: State,
    /// The host's id for it.
    #[serde(default, deserialize_with = "string_or_number")]
    pub id: Option<String>,
    /// Its head commit.
    #[serde(default)]
    pub head: Option<Sha>,
    /// The branch it targets.
    #[serde(default)]
    pub target: Option<String>,
    /// `pending`, `failing` or `passing`.
    #[serde(default)]
    pub checks: Option<String>,
    /// The names of failing checks.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub failing: Vec<String>,
    /// Whether it conflicts with its target.
    #[serde(default)]
    pub conflicting: Option<bool>,
    /// `approved` or `changes`.
    #[serde(default)]
    pub review: Option<String>,
    /// Who opened it.
    #[serde(default)]
    pub author: Option<String>,
    /// It comes from a fork, whose branch only shares the name.
    #[serde(default)]
    pub fork: Option<bool>,
    /// Its link.
    #[serde(default)]
    pub url: Option<String>,
}

fn string_or_number<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let v = Option::<serde_json::Value>::deserialize(d)?;
    Ok(match v {
        Some(serde_json::Value::String(s)) => Some(s),
        Some(serde_json::Value::Number(n)) => Some(n.to_string()),
        _ => None,
    })
}

fn null_as_empty<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    Ok(Option::<Vec<String>>::deserialize(d)?.unwrap_or_default())
}

impl Request {
    /// How to name it: its link, else `#id`, else its state.
    pub fn label(&self) -> String {
        match (&self.url, &self.id) {
            (Some(u), _) => u.clone(),
            (None, Some(id)) => format!("#{id}"),
            (None, None) => format!("a {:?} request", self.state).to_lowercase(),
        }
    }
}

/// Reads `state`'s output: a JSON array, or one object read as an array of one.
pub fn parse(text: &str) -> Result<Vec<Request>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let value: serde_json::Value = serde_json::from_str(text)
        .map_err(|e| format!("`[land] state` printed something that isn't JSON: {e}"))?;
    let list = match value {
        serde_json::Value::Array(a) => a,
        v @ serde_json::Value::Object(_) => vec![v],
        _ => return Err("`[land] state` must print a JSON array of requests".to_string()),
    };
    list.into_iter()
        .map(|v| {
            serde_json::from_value(v).map_err(|e| {
                format!("a request in `[land] state`'s output is not in the documented form: {e}")
            })
        })
        .collect()
}

/// Which request is the branch's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Pick {
    /// This one, and by which rule.
    One(Request, &'static str),
    /// The recorded request is gone.
    Gone(String),
    /// Several could be; none is picked.
    Several(Vec<Request>),
    /// None: `request` runs.
    None,
}

/// What git-paw has on record to know a branch's request by.
#[derive(Debug, Clone, Copy, Default)]
pub struct Known<'a> {
    /// The id of the request it follows.
    pub id: Option<&'a str>,
    /// Its link: all there is when the host didn't list it yet right after it
    /// was opened.
    pub url: Option<&'a str>,
    /// Where the branch lands now.
    pub target: Option<&'a str>,
    /// The tips git-paw pushed, oldest first.
    pub pushed: &'a [Sha],
    /// The logins git-paw opened requests as.
    pub me: &'a [String],
}

impl Known<'_> {
    /// Whether `r` is the recorded request.
    fn is(&self, r: &Request) -> bool {
        match self.id {
            Some(id) => r.id.as_deref() == Some(id),
            None => self.url.is_some() && r.url.as_deref() == self.url,
        }
    }
}

/// Picks the branch's request: the recorded one; else one whose head git-paw
/// pushed (open first, then the newest); else an open one whose head is in
/// the local history (adopted); else, for a host with no ids or heads, the
/// only open one or the only one. One from a fork is somebody else's branch of
/// the same name, and anyone can put a pushed commit in a fork: it counts only
/// when it is the recorded one, or the person's own.
pub fn pick(reqs: &[Request], known: &Known<'_>, in_history: &dyn Fn(&str) -> bool) -> Pick {
    let pushed = known.pushed;
    let mut reqs = reqs.to_vec();
    reqs.retain(|r| {
        r.fork != Some(true)
            || known.is(r)
            || (r.author.as_ref().is_some_and(|a| known.me.contains(a))
                && r.head.as_ref().is_some_and(|h| pushed.contains(h)))
    });
    if let Some(what) = known.id.or(known.url) {
        // Some hosts print no links, so go by the id whenever it is known.
        let named = |r: &Request| match known.id {
            Some(_) => r.id.is_some(),
            None => r.url.is_some(),
        };
        let found = reqs.iter().find(|r| known.is(r));
        // Someone closed it and opened another from the same commits.
        if let Some(old) = found.filter(|r| r.state == State::Closed) {
            let sent = |h: &Sha| pushed.contains(h) || old.head.as_ref() == Some(h);
            let mut new: Vec<&Request> = reqs.iter().collect();
            new.retain(|r| r.state != State::Closed && r.head.as_ref().is_some_and(sent));
            // One into another branch doesn't stand in for it.
            new.retain(|r| r.target == old.target || r.target.as_deref() == known.target);
            new.sort_by_key(|r| r.state != State::Open);
            if let Some(r) = new.first() {
                return Pick::One((*r).clone(), "opened instead of the recorded one");
            }
        }
        return match found {
            Some(r) => Pick::One(r.clone(), "recorded"),
            None if reqs.iter().any(named) || reqs.is_empty() => Pick::Gone(what.to_string()),
            None => {
                let (id, url) = (None, None);
                pick(&reqs, &Known { id, url, ..*known }, in_history)
            }
        };
    }
    let rank = |r: &Request| -> Option<usize> {
        let head = r.head.as_deref()?;
        pushed.iter().rposition(|p| p == head)
    };
    let mut ours: Vec<&Request> = reqs.iter().filter(|r| rank(r).is_some()).collect();
    if !ours.is_empty() {
        ours.sort_by_key(|r| (r.state != State::Open, std::cmp::Reverse(rank(r))));
        return Pick::One(ours[0].clone(), "pushed by git-paw");
    }
    let adopt: Vec<&Request> = reqs
        .iter()
        .filter(|r| r.state == State::Open && r.head.as_deref().is_some_and(in_history))
        .collect();
    match adopt.len() {
        1 => return Pick::One(adopt[0].clone(), "adopted"),
        n if n > 1 => return Pick::Several(adopt.into_iter().cloned().collect()),
        _ => {}
    }
    if reqs.iter().all(|r| r.id.is_none() && r.head.is_none()) {
        let open: Vec<&Request> = reqs.iter().filter(|r| r.state == State::Open).collect();
        return match (open.len(), reqs.len()) {
            (1, _) => Pick::One(open[0].clone(), "the only open request"),
            (0, 1) => Pick::One(reqs[0].clone(), "the only request"),
            (0, 0) => Pick::None,
            _ => Pick::Several(reqs),
        };
    }
    let mut open = reqs;
    open.retain(|r| r.state == State::Open);
    if open.is_empty() {
        Pick::None
    } else {
        Pick::Several(open)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(
        reqs: &[Request],
        id: Option<&str>,
        pushed: &[Sha],
        in_history: &dyn Fn(&str) -> bool,
    ) -> Pick {
        let known = Known {
            id,
            pushed,
            ..Known::default()
        };
        super::pick(reqs, &known, in_history)
    }

    fn r(state: State, id: Option<&str>, head: Option<&str>) -> Request {
        Request {
            state,
            id: id.map(Into::into),
            head: head.map(Into::into),
            ..Request::default()
        }
    }

    #[test]
    fn parses_arrays_single_objects_and_numbers() {
        let list = parse(
            r#"[{"state":"open","id":412,"head":"abc","checks":"failing","failing":["test"]}]"#,
        )
        .unwrap();
        assert_eq!(list[0].id.as_deref(), Some("412"));
        assert_eq!(list[0].failing, vec!["test"]);
        assert_eq!(
            parse(r#"{"state":"merged"}"#).unwrap()[0].state,
            State::Merged
        );
        assert!(parse("").unwrap().is_empty());
        assert!(parse("[]").unwrap().is_empty());
        assert!(parse(r#"[{"id":1}]"#).is_err());
        assert!(parse("nope").is_err());
        assert!(parse(r#"[{"state":"draft"}]"#).is_err());
    }

    #[test]
    fn picking_follows_the_documented_order() {
        let no = |_: &str| false;
        let yes = |_: &str| true;
        let merged_old = r(State::Merged, Some("1"), Some("old"));
        let open_new = r(State::Open, Some("2"), Some("new"));
        let reqs = vec![merged_old.clone(), open_new.clone()];
        // 1. The recorded id, even when merged.
        assert_eq!(
            pick(&reqs, Some("1"), &[], &no),
            Pick::One(merged_old.clone(), "recorded")
        );
        assert_eq!(pick(&reqs, Some("9"), &[], &no), Pick::Gone("9".into()));
        // Closed, it gives way to one opened from a pushed commit.
        let shut = r(State::Closed, Some("1"), Some("old"));
        let next = r(State::Merged, Some("3"), Some("new"));
        let sent = ["new".to_string()];
        let of = |reqs: &[Request], sent: &[Sha]| match pick(reqs, Some("1"), sent, &no) {
            Pick::One(x, _) => x.id.unwrap(),
            other => panic!("{other:?}"),
        };
        let three = [shut.clone(), next, open_new.clone()];
        assert_eq!(of(&three, &sent), "2");
        assert_eq!(of(&three[..2], &sent), "3");
        assert_eq!(of(&three, &[]), "1");
        // One into another branch doesn't stand in for it.
        let mut aside = three[1].clone();
        aside.target = Some("staging".into());
        assert_eq!(of(&[shut.clone(), aside], &sent), "1");
        // 2. A head git-paw pushed: open first, then the newest.
        let pushed = vec!["old".to_string(), "new".to_string()];
        assert_eq!(
            pick(&reqs, None, &pushed, &no),
            Pick::One(open_new.clone(), "pushed by git-paw")
        );
        let both_merged = vec![merged_old.clone(), r(State::Merged, Some("2"), Some("new"))];
        assert!(
            matches!(pick(&both_merged, None, &pushed, &no), Pick::One(x, _) if x.id.as_deref() == Some("2"))
        );
        // A reused branch name: last week's merged request is not this one.
        assert_eq!(
            pick(std::slice::from_ref(&merged_old), None, &["x".into()], &no),
            Pick::None
        );
        // 3. An open request whose head is in the local history is adopted.
        assert_eq!(
            pick(std::slice::from_ref(&open_new), None, &[], &yes),
            Pick::One(open_new.clone(), "adopted")
        );
        // 4. No ids or heads: the only open one, or the only one.
        let bare_open = r(State::Open, None, None);
        let bare_merged = r(State::Merged, None, None);
        assert!(
            matches!(pick(&[bare_merged.clone(), bare_open.clone()], None, &[], &no), Pick::One(x, _) if x.state == State::Open)
        );
        assert!(matches!(
            pick(std::slice::from_ref(&bare_merged), None, &[], &no),
            Pick::One(..)
        ));
        // 5. Several left: none picked.
        let two = vec![
            r(State::Open, Some("3"), Some("a")),
            r(State::Open, Some("4"), Some("b")),
        ];
        assert!(matches!(pick(&two, None, &[], &yes), Pick::Several(v) if v.len() == 2));
        assert!(matches!(pick(&two, None, &[], &no), Pick::Several(v) if v.len() == 2));
        assert_eq!(pick(&[], None, &[], &no), Pick::None);
    }

    #[test]
    fn a_forks_branch_of_the_same_name_is_not_this_one() {
        let yes = |_: &str| true;
        let fork = Request {
            fork: Some(true),
            ..r(State::Open, Some("5"), Some("theirs"))
        };
        let one = std::slice::from_ref(&fork);
        assert_eq!(pick(one, None, &[], &yes), Pick::None);
        assert!(matches!(pick(one, Some("5"), &[], &yes), Pick::One(..)));
        // Anyone can put a commit git-paw pushed in a fork, so only its author
        // tells whether the request is the person's own.
        let (pushed, me) = (["theirs".to_string()], ["me".to_string()]);
        let known = Known {
            pushed: &pushed,
            me: &me,
            ..Known::default()
        };
        assert_eq!(super::pick(one, &known, &yes), Pick::None);
        let mut by = fork.clone();
        by.author = Some("them".into());
        let pick_by = |r: &Request| super::pick(std::slice::from_ref(r), &known, &yes);
        assert_eq!(pick_by(&by), Pick::None);
        by.author = Some("me".into());
        assert!(matches!(pick_by(&by), Pick::One(..)));
    }

    #[test]
    fn a_request_known_only_by_its_link_is_found_by_it() {
        let yes = |_: &str| true;
        let mut mine = r(State::Open, Some("7"), Some("x"));
        mine.url = Some("https://host/7".into());
        let theirs = Request {
            url: Some("https://host/8".into()),
            ..r(State::Open, Some("8"), Some("x"))
        };
        let known = Known {
            url: Some("https://host/7"),
            ..Known::default()
        };
        let list = [theirs.clone(), mine.clone()];
        assert_eq!(
            super::pick(&list, &known, &yes),
            Pick::One(mine, "recorded")
        );
        let list = [theirs];
        assert!(matches!(super::pick(&list, &known, &yes), Pick::Gone(_)));
        // A host that prints no links: found by the commit git-paw pushed.
        let pushed = ["x".to_string()];
        let known = Known {
            pushed: &pushed,
            ..known
        };
        let list = [r(State::Open, Some("7"), Some("x"))];
        assert!(matches!(super::pick(&list, &known, &yes), Pick::One(..)));
    }
}

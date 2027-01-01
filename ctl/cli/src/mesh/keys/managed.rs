//! Keep enough information on the target to withdraw just the affected
//! grants when a signed group update arrives, even after a process restart.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Change, Error, Role, State, Trust, View, edit_file, fingerprint, store};
use crate::mesh::{certificates, identity::digest};

const MARKER: &str = "ctl-mesh-v2:";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
  scope: String,
  subject: Uuid,
  // Raw public keys require both members to remain in the signed index.
  // CA entries are bound to a specific group revision instead.
  controller: Option<String>,
  approval: String,
}

fn scope(trust: &Trust, view: &View) -> Result<String, Error> {
  let target = view.require(trust.local(), Role::Target)?;
  digest(&(&trust.authority, target.admission, view.name()))
}

impl Grant {
  fn matches(&self, scope: &str, subject: Uuid, ca: bool) -> bool {
    self.scope == scope && self.subject == subject && self.controller.is_none() == ca
  }

  fn valid(&self, trust: &Trust, view: &View) -> Result<bool, Error> {
    if view.require(trust.local(), Role::Target).is_err() || self.scope != scope(trust, view)? {
      return Ok(false);
    }
    Ok(match &self.controller {
      Some(controller) => view.includes(controller) && view.includes(&self.approval),
      None => self.approval == view.id()?,
    })
  }

  fn line(&self, key: &str, expires: i64, ca: &str) -> Result<String, Error> {
    let when = certificates::expiry(expires)?;
    let body = format!("expiry-time=\"{when}\"{ca} {key}");
    let data = URL_SAFE_NO_PAD.encode(serde_json::to_vec(self)?);
    let checksum = digest(&(&body, &data))?;
    Ok(format!("{body} {MARKER}{data}.{checksum}"))
  }
}

// A checksum is an edit detector, not an authorization mechanism. If someone
// changed options or the key, stop rather than replacing a restricted line.
fn parse(line: &[u8]) -> Result<Option<(Grant, &str)>, Error> {
  // SSH comments can contain arbitrary bytes. Identify the tag before
  // decoding so that an edited grant cannot be mistaken for an unrelated key.
  if !line
    .split(u8::is_ascii_whitespace)
    .any(|field| field.starts_with(MARKER.as_bytes()))
  {
    return Ok(None);
  }
  let changed = || {
    Error::Invalid(
      "A mesh authorized_keys entry was edited. Review it on the target before retrying.",
    )
  };
  let (prefix, tag) = std::str::from_utf8(line)
    .map_err(|_| changed())?
    .trim_end_matches(['\r', '\n'])
    .rsplit_once(MARKER)
    .ok_or_else(changed)?;
  let body = prefix.strip_suffix(' ').ok_or_else(changed)?;
  let (data, checksum) = tag.split_once('.').ok_or_else(changed)?;
  if data.len() > 1024 || digest(&(&body, &data))? != checksum {
    return Err(changed());
  }
  let grant = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(data).map_err(|_| changed())?)
    .map_err(|_| changed())?;
  let (_, key) = body.split_once(' ').ok_or_else(changed)?;
  fingerprint(key)?;
  Ok(Some((grant, key)))
}

fn upsert(grant: &Grant, key: &str, expires: i64, ca: &str) -> Result<bool, Error> {
  let entry = grant.line(key, expires, ca)?;
  let blob = key.strip_prefix("ssh-ed25519 ").ok_or(Error::PublicKey)?;
  edit_file(true, |bytes| {
    let mut result = Vec::new();
    let mut found = false;
    for line in bytes.split_inclusive(|c| *c == b'\n') {
      if let Some((old, previous)) = parse(line)?
        && old.matches(&grant.scope, grant.subject, grant.controller.is_none())
      {
        if found || key != previous {
          return Err(Error::Invalid(
            "Revoke the previous mesh key before replacing it.",
          ));
        }
        found = true;
        result.extend_from_slice(entry.as_bytes());
        result.push(b'\n');
      } else {
        if line
          .split(u8::is_ascii_whitespace)
          .any(|field| field == blob.as_bytes())
        {
          return Err(Error::Invalid(
            "This key already has a different authorized_keys entry. Review it before granting access.",
          ));
        }
        result.extend_from_slice(line);
      }
    }
    if !found {
      if !result.is_empty() && !result.ends_with(b"\n") {
        result.push(b'\n');
      }
      result.extend_from_slice(entry.as_bytes());
      result.push(b'\n');
    }
    Ok(result)
  })
}

fn remove_if(remove: impl Fn(&Grant, &str) -> Result<bool, Error>) -> Result<bool, Error> {
  edit_file(false, |bytes| {
    let mut result = Vec::new();
    for line in bytes.split_inclusive(|c| *c == b'\n') {
      if let Some((grant, key)) = parse(line)?
        && remove(&grant, key)?
      {
        continue;
      }
      result.extend_from_slice(line);
    }
    Ok(result)
  })
}

pub(super) fn change(
  trust: &Trust,
  view: &View,
  approver: Uuid,
  change: &Change,
) -> Result<bool, Error> {
  let approval = view.require(approver, Role::Approve)?;
  let scope = scope(trust, view)?;
  match change {
    Change::Grant {
      request, expires, ..
    } => {
      if request.authorize(trust)? != view {
        return Err(Error::Permission);
      }
      let controller = &request.proof.as_ref().ok_or(Error::Permission)?.controller;
      let grant = Grant {
        scope,
        subject: controller.id(),
        controller: Some(digest(controller)?),
        approval: digest(approval)?,
      };
      upsert(
        &grant,
        &request.public_key,
        expires.ok_or(Error::Permission)?,
        "",
      )
    }
    Change::Revoke {
      requester_id,
      fingerprint: expected,
    } => remove_if(|grant, key| {
      Ok(grant.matches(&scope, *requester_id, false) && &fingerprint(key)? == expected)
    }),
  }
}

pub(in crate::mesh) fn issuer(
  state: &State,
  group: &str,
  issuer: Uuid,
  expires: Option<i64>,
) -> Result<bool, Error> {
  let trust = state.trust()?;
  let view = trust.group(group)?;
  let _lock = store::guard(Some(state))?;
  let scope = scope(trust, view)?;
  let Some(expires) = expires else {
    return remove_if(|grant, _| Ok(grant.matches(&scope, issuer, true)));
  };
  view.require(trust.local(), Role::Target)?;
  let member = view.require(issuer, Role::Approve)?;
  let key = certificates::issuer_public(&member.device)?;
  let principal = certificates::principal(view, trust.local())?;
  let grant = Grant {
    scope,
    subject: issuer,
    controller: None,
    approval: view.id()?,
  };
  upsert(
    &grant,
    &key,
    expires,
    &format!(",cert-authority,principals=\"{principal}\""),
  )
}

pub(in crate::mesh) fn reconcile(previous: &Trust, current: &Trust) -> Result<(), Error> {
  let mut affected = Vec::new();
  for old in &previous.groups {
    if old.require(previous.local(), Role::Target).is_ok()
      && current.group(old.name()).ok() != Some(old)
    {
      affected.push((scope(previous, old)?, current.group(old.name()).ok()));
    }
  }
  if !affected.is_empty() {
    remove_if(|grant, _| {
      for (scope, next) in &affected {
        if &grant.scope == scope {
          return Ok(match next {
            None => true,
            Some(view) => !grant.valid(current, view)?,
          });
        }
      }
      Ok(false)
    })?;
  }
  Ok(())
}

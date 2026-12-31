use super::*;

#[test]
fn identity_lock_excludes_other_owners_and_forget_removes_only_the_selected_identity() {
  let root = std::env::temp_dir().join(format!("ctld-ts-{}", uuid::Uuid::new_v4()));
  let first = storage(&root, "../first").unwrap();
  let second = storage(&root, "second").unwrap();
  assert!(first.state.starts_with(root.join("tailscale")));
  assert!(storage(&root, "../first").is_err());
  vpn_vault::fixture_key(&first.state).unwrap();
  vpn_vault::fixture_key(&second.state).unwrap();
  let (one, lock) = first.unlock().unwrap();
  let (two, other) = second.unlock().unwrap();
  assert!(!one.state_key.eq(&two.state_key));
  drop(lock);
  let (again, lock) = storage(&root, "../first").unwrap().unlock().unwrap();
  assert!(one.state_key.eq(&again.state_key));
  drop(lock);
  storage(&root, "../first").unwrap().forget().unwrap();
  assert!(vpn_vault::key(&one.state_file, false).is_err());
  assert!(vpn_vault::key(&two.state_file, false).is_ok());
  drop(other);
  storage(&root, "second").unwrap().forget().unwrap();
  fs::remove_dir_all(root).unwrap();
}

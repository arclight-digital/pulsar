//! Where the sandboxes' homes are when nothing says: in a binary of its
//! own, since the place is read once from the environment.

#[test]
fn the_sandboxes_homes_are_under_the_users_data_folder() {
    std::env::remove_var("PULSAR_SANDBOX_HOMES");
    std::env::remove_var("XDG_DATA_HOME");
    std::env::set_var("HOME", "/home/u/");
    assert_eq!(pulsar_gui::SANDBOX_HOMES.to_str(), Some("/home/u/.local/share/pulsar/sandbox"));
}

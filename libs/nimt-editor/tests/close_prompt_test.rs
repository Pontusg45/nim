#[test]
fn close_prompt_answers() {
    use nimt_editor::view::{close_action, CloseAction, CLOSE_ANSWERS};
    assert_eq!(CLOSE_ANSWERS[0], "Save");
    assert_eq!(close_action(0), CloseAction::SaveThenProceed);
    assert_eq!(close_action(1), CloseAction::Proceed);
    assert_eq!(close_action(2), CloseAction::Stay);
}

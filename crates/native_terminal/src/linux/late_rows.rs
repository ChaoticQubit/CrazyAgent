use super::*;

#[test]
fn a_key_a_method_holds_as_the_program_ends_is_not_typed_into_the_next() {
    let row = "a_key_a_method_holds_as_the_program_ends_is_not_typed_into_the_next";
    let Some(stage) = Stage::set(row, &[System::X11]) else {
        return;
    };
    let clip = Rc::new(Clip::new());
    let (signals, seen) = open(&stage, &clip, BOX);
    let late = Late::new();
    sit(&stage, &signals);
    let hands = Hands::new();
    let says = |text: &str| signals.inner.method.emit_by_name::<()>("commit", &[&text]);
    hands.tap(&[], hands.code("a"));
    late.has(2);
    signals.forget();
    run_for(REST);
    says("late");
    seen.gets_nothing("the method has a key of the program that ended");
    late.puts_back();
    seen.gets_nothing("the key was typed for the program that ended");
    hands.tap(&[], hands.code("b"));
    late.has(2);
    late.puts_back();
    seen.gets(b"b");
}

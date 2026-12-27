#[path = "../editor-ui/compile.rs"]
mod ui;

fn main() {
    ui::compile("app.slint");
}

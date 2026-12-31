#[derive(Default)]
pub struct Args { pub group: Option<uuid::Uuid> }
pub fn open(_: Args) {}
pub fn edit(_: uuid::Uuid) {}

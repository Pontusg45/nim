use std::io::Read;

use crate::format::AstFile;
use crate::{Language, parser};

pub enum SourceFormat {
    Source(Language),
    AstBinary,
}

pub fn load_ast<R: Read>(reader: &mut R, format: SourceFormat) -> crate::Result<AstFile> {
    match format {
        SourceFormat::AstBinary => AstFile::read_from(reader),
        SourceFormat::Source(lang) => {
            let mut source = String::new();
            reader.read_to_string(&mut source)?;
            parser::parse(&source, lang)
        }
    }
}

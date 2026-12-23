#[macro_use]
extern crate log;

mod cite;
mod cluster;
mod key_set;
mod xml;

pub use cite::*;
use citeproc_io::output::markup::Markup;
pub use cluster::*;
pub use key_set::KeySet;
pub use xml::*;

pub fn safe_default(db: &mut (impl cite::CiteDatabase + xml::LocaleDatabase + xml::StyleDatabase)) {
    use std::sync::Arc;
    db.set_style(Default::default());
    db.set_formatter(Markup::html());
    db.set_all_keys(Default::default());
    db.set_all_uncited(Default::default());
    db.set_all_cluster_ids(Arc::new(Default::default()));
    db.set_clusters_ordered(Arc::new(Default::default()));
    db.set_locale_input_langs(Default::default());
    db.set_default_lang_override(Default::default());
}

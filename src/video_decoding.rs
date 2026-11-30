use gst::prelude::*;
use gstreamer as gst;

/// Select software video decoders before any GTK media backend is created.
/// Rank changes belong to this process; no environment or settings are written.
pub fn software_only() -> Result<(), gtk::glib::Error> {
    gst::init()?;
    for (factory, _) in hardware_decoders() {
        factory.set_rank(gst::Rank::NONE);
    }
    Ok(())
}

pub(crate) fn hardware_decoders() -> Vec<(gst::ElementFactory, gst::Rank)> {
    gst::ElementFactory::factories_with_type(
        gst::ElementFactoryType::DECODER | gst::ElementFactoryType::MEDIA_VIDEO,
        gst::Rank::NONE,
    )
    .into_iter()
    .filter(|factory| factory.has_type(gst::ElementFactoryType::HARDWARE))
    .map(|factory| {
        let rank = factory.rank();
        (factory, rank)
    })
    .collect()
}

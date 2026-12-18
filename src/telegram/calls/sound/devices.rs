use super::*;

pub(super) struct Endpoint {
    pub info: CallDevice,
    device: Option<gst::Device>,
}

impl Endpoint {
    pub fn element(&self) -> Result<gst::Element> {
        let Some(device) = &self.device else {
            return synthetic(self.info.input);
        };
        let element = device.create_element(None)?;
        #[cfg(windows)]
        element.set_property("low-latency", true);
        Ok(element)
    }
}

fn synthetic(input: bool) -> Result<gst::Element> {
    Ok(if input {
        gst::ElementFactory::make("audiotestsrc")
            .property("is-live", true)
            .property_from_str("wave", "silence")
            .build()?
    } else {
        gst::ElementFactory::make("fakesink").build()?
    })
}

pub(super) fn default_element(input: bool, test: bool) -> Result<gst::Element> {
    if test {
        return synthetic(input);
    }
    let factory = match (cfg!(windows), input) {
        (true, true) => "wasapi2src",
        (true, false) => "wasapi2sink",
        (false, true) => "autoaudiosrc",
        (false, false) => "autoaudiosink",
    };
    let element = gst::ElementFactory::make(factory).build()?;
    #[cfg(windows)]
    element.set_property("low-latency", true);
    Ok(element)
}

// Only inspect elements in NULL state. Never open an unselected capture device.
fn endpoint(device: gst::Device) -> Option<Endpoint> {
    let input = match device.device_class().as_str() {
        "Audio/Source" => true,
        "Audio/Sink" => false,
        _ => return None,
    };
    let element = device.create_element(None).ok()?;
    let factory = element.factory()?.name().to_string();
    #[cfg(windows)]
    if factory != if input { "wasapi2src" } else { "wasapi2sink" }
        || (input && element.property::<bool>("loopback"))
    {
        return None;
    }
    let id = element
        .find_property("device")
        .and_then(|_| element.property_value("device").get::<String>().ok())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let props = device.properties()?;
            ["device.id", "device.path", "node.name", "object.path"]
                .iter()
                .find_map(|key| props.get::<String>(*key).ok().filter(|s| !s.is_empty()))
        })
        .unwrap_or_else(|| device.display_name().to_string());
    let info = CallDevice {
        input,
        name: device.display_name().to_string(),
        id: format!("{factory}:{id}"),
    };
    Some(Endpoint {
        info,
        device: Some(device),
    })
}

pub(super) fn scan(test: bool) -> Vec<Endpoint> {
    if test {
        return [true, false]
            .map(|input| Endpoint {
                info: CallDevice {
                    input,
                    name: "Test".into(),
                    id: format!("test-{input}"),
                },
                device: None,
            })
            .into();
    }
    #[cfg(windows)]
    let list = {
        let Some(provider) = gst::DeviceProviderFactory::by_name("wasapi2deviceprovider") else {
            return vec![];
        };
        if provider.start().is_err() {
            return vec![];
        }
        let list = provider.devices();
        provider.stop();
        list
    };
    #[cfg(not(windows))]
    let list = {
        let monitor = gst::DeviceMonitor::new();
        monitor.add_filter(Some("Audio/Source"), None);
        monitor.add_filter(Some("Audio/Sink"), None);
        monitor.devices()
    };
    let mut devices = Vec::<Endpoint>::new();
    for device in list.into_iter().filter_map(endpoint) {
        if !devices
            .iter()
            .any(|e| e.info.id == device.info.id && e.info.input == device.info.input)
        {
            devices.push(device);
        }
    }
    devices
}

#[cfg(windows)]
#[test]
#[ignore = "requires the packaged WASAPI2 provider"]
fn windows_endpoint_discovery() {
    gst::init().unwrap();
    let list = scan(false);
    let inputs = list.iter().filter(|e| e.info.input).count();
    eprintln!(
        "Audio endpoints: {} input, {} output",
        inputs,
        list.len() - inputs
    );
    for endpoint in list {
        let element = endpoint.element().unwrap();
        assert_eq!(element.current_state(), gst::State::Null);
        assert!(!endpoint.info.name.is_empty());
        assert!(endpoint.info.id.contains('{'));
    }
}

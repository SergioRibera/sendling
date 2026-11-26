//! `WinRT` backend.
//!
//! Scanning uses `BluetoothLEAdvertisementWatcher`. Advertising first tries
//! `BluetoothLEAdvertisementPublisher` with a raw Service Data section;
//! Microsoft documents that section
//! type as reserved for the publisher, so when it is refused the beacon is
//! published through a `GattServiceProvider` for the same UUID instead,
//! which does carry service data (Windows 10 1903 and later). Service data
//! larger than a legacy advertisement uses extended advertising
//! (Windows 10 2004 and later).

use windows::Devices::Bluetooth::Advertisement::{
    BluetoothLEAdvertisementDataSection, BluetoothLEAdvertisementPublisher,
    BluetoothLEAdvertisementPublisherStatus, BluetoothLEAdvertisementReceivedEventArgs,
    BluetoothLEAdvertisementWatcher, BluetoothLEScanningMode,
};
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattServiceProvider, GattServiceProviderAdvertisingParameters,
};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};
use windows::core::GUID;

use crate::{BleError, Reporter, WATCHED, uuid16};

/// Advertising data type "Service Data - 16-bit UUID".
const SERVICE_DATA_16: u8 = 0x16;
/// Service data larger than this needs extended advertising.
const LEGACY_SERVICE_DATA: usize = 31 - 4;

#[derive(Debug)]
pub(crate) struct Scan {
    watcher: BluetoothLEAdvertisementWatcher,
    token: i64,
}

impl Drop for Scan {
    fn drop(&mut self) {
        let _ = self.watcher.Stop();
        let _ = self.watcher.RemoveReceived(self.token);
    }
}

#[derive(Debug)]
pub(crate) enum Advertisement {
    Publisher(BluetoothLEAdvertisementPublisher),
    Gatt(GattServiceProvider),
}

impl Drop for Advertisement {
    fn drop(&mut self) {
        let _ = match self {
            Self::Publisher(publisher) => publisher.Stop(),
            Self::Gatt(provider) => provider.StopAdvertising(),
        };
    }
}

#[expect(clippy::unused_async, reason = "same signature as the other platforms")]
pub(crate) async fn scan(reporter: Reporter) -> Result<Scan, BleError> {
    let watcher = BluetoothLEAdvertisementWatcher::new()
        .map_err(BleError::platform("creating the watcher"))?;
    watcher
        .SetScanningMode(BluetoothLEScanningMode::Active)
        .map_err(BleError::platform("setting the scanning mode"))?;
    let handler = TypedEventHandler::<
        BluetoothLEAdvertisementWatcher,
        BluetoothLEAdvertisementReceivedEventArgs,
    >::new(move |_, args| {
        if let Ok(args) = args.ok() {
            on_advertisement(args, &reporter);
        }
        Ok(())
    });
    let token = watcher
        .Received(&handler)
        .map_err(BleError::platform("subscribing to advertisements"))?;
    watcher
        .Start()
        .map_err(BleError::platform("starting the watcher"))?;
    Ok(Scan { watcher, token })
}

fn on_advertisement(args: &BluetoothLEAdvertisementReceivedEventArgs, reporter: &Reporter) {
    if reporter.is_closed() {
        return;
    }
    let Ok(sections) = args.Advertisement().and_then(|a| a.DataSections()) else {
        return;
    };
    for section in sections {
        if section.DataType().ok() != Some(SERVICE_DATA_16) {
            continue;
        }
        let Some(data) = section.Data().ok().and_then(|buffer| read(&buffer)) else {
            continue;
        };
        // The section starts with the 16-bit UUID, little-endian.
        let Some((uuid, payload)) = data.split_first_chunk::<2>() else {
            continue;
        };
        let uuid = uuid16(u16::from_le_bytes(*uuid));
        if WATCHED.contains(&uuid) {
            let address = args
                .BluetoothAddress()
                .map(|a| format!("{a:012X}"))
                .unwrap_or_default();
            reporter.service_data(address, args.RawSignalStrengthInDBm().ok(), uuid, payload);
        }
    }
}

pub(crate) async fn advertise(uuid: u16, service_data: Vec<u8>) -> Result<Advertisement, BleError> {
    match publish(uuid, &service_data) {
        Ok(publisher) => Ok(Advertisement::Publisher(publisher)),
        Err(err) => {
            tracing::debug!("publisher refused the service data ({err}); using a GATT service");
            gatt(uuid, &service_data).await.map(Advertisement::Gatt)
        }
    }
}

fn publish(
    uuid: u16,
    service_data: &[u8],
) -> windows::core::Result<BluetoothLEAdvertisementPublisher> {
    let mut section_data = uuid.to_le_bytes().to_vec();
    section_data.extend_from_slice(service_data);
    let section =
        BluetoothLEAdvertisementDataSection::Create(SERVICE_DATA_16, &buffer(&section_data)?)?;
    let publisher = BluetoothLEAdvertisementPublisher::new()?;
    if service_data.len() > LEGACY_SERVICE_DATA {
        publisher.SetUseExtendedAdvertisement(true)?;
    }
    publisher
        .Advertisement()?
        .DataSections()?
        .Append(&section)?;
    publisher.Start()?;
    if publisher.Status()? == BluetoothLEAdvertisementPublisherStatus::Aborted {
        return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
            0x8000_4004_u32.cast_signed(), // E_ABORT
        )));
    }
    Ok(publisher)
}

async fn gatt(uuid: u16, service_data: &[u8]) -> Result<GattServiceProvider, BleError> {
    let uuid = GUID::from_u128(uuid16(uuid).as_u128());
    let result = GattServiceProvider::CreateAsync(uuid)
        .map_err(BleError::platform("creating the GATT service"))?
        .await
        .map_err(BleError::platform("creating the GATT service"))?;
    let provider = result
        .ServiceProvider()
        .map_err(BleError::platform("creating the GATT service"))?;
    let parameters = GattServiceProviderAdvertisingParameters::new()
        .map_err(BleError::platform("preparing the advertisement"))?;
    parameters
        .SetIsDiscoverable(true)
        .and_then(|()| parameters.SetIsConnectable(false))
        .and_then(|()| parameters.SetServiceData(&buffer(service_data)?))
        .map_err(BleError::platform("preparing the advertisement"))?;
    provider
        .StartAdvertisingWithParameters(&parameters)
        .map_err(BleError::platform("starting the advertisement"))?;
    Ok(provider)
}

fn buffer(bytes: &[u8]) -> windows::core::Result<IBuffer> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(bytes)?;
    writer.DetachBuffer()
}

fn read(buffer: &IBuffer) -> Option<Vec<u8>> {
    let reader = DataReader::FromBuffer(buffer).ok()?;
    let len = reader.UnconsumedBufferLength().ok()?;
    let mut out = vec![0; usize::try_from(len).ok()?];
    reader.ReadBytes(&mut out).ok()?;
    Some(out)
}

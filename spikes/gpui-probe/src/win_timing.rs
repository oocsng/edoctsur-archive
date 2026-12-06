//! Times the Windows calls gpui makes before it hands control to us, one by one, with no gpui code involved.
use std::time::Instant;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device};
use windows::Win32::Graphics::DirectWrite::{DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory5};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory6};
use windows::Win32::System::Ole::OleInitialize;

fn ms(t: Instant) -> String {
    format!("{:.1} ms", t.elapsed().as_secs_f64() * 1000.0)
}

pub fn run() {
    unsafe {
        let t = Instant::now();
        OleInitialize(None).unwrap();
        println!("OleInitialize: {}", ms(t));

        let t = Instant::now();
        let factory: IDXGIFactory6 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS::default()).unwrap();
        println!("CreateDXGIFactory2: {}", ms(t));

        for i in 0.. {
            let Ok(adapter) = factory.EnumAdapters(i) else { break };
            let adapter: IDXGIAdapter1 = windows::core::Interface::cast(&adapter).unwrap();
            let desc = adapter.GetDesc1().unwrap();
            let name = String::from_utf16_lossy(&desc.Description);
            let name = name.trim_matches(char::from(0));
            for round in 0..2 {
                let t = Instant::now();
                let mut device: Option<ID3D11Device> = None;
                let r = D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    None,
                );
                println!("adapter {i} {name:?} (vendor {:#x}) D3D11CreateDevice #{round}: {} ok={}", desc.VendorId, ms(t), r.is_ok());
            }
        }

        let t = Instant::now();
        let dw: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
        println!("DWriteCreateFactory: {}", ms(t));
        for check in [true, false] {
            let t = Instant::now();
            let mut coll = None;
            dw.GetSystemFontCollection(false, &mut coll, check).unwrap();
            let coll = coll.unwrap();
            println!("GetSystemFontCollection(checkForUpdates={check}): {}  families={}", ms(t), coll.GetFontFamilyCount());
            let t = Instant::now();
            let set = coll.GetFontSet().unwrap();
            println!("  GetFontSet: {}  faces={}", ms(t), set.GetFontCount());
        }
    }
}

use std::mem::{self, zeroed};
use std::ptr;
use winapi::shared::dxgi::{
    CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput, IID_IDXGIFactory1,
    DXGI_OUTPUT_DESC,
};
use winapi::shared::windef::*;
use winapi::shared::winerror::*;
use winapi::um::winuser::UnionRect;
use wio::com::ComPtr;

fn hr_failed(hr: HRESULT) -> bool {
    hr < 0
}

fn create_dxgi_factory_1() -> ComPtr<IDXGIFactory1> {
    unsafe {
        let mut factory = ptr::null_mut();
        let hr = CreateDXGIFactory1(&IID_IDXGIFactory1, &mut factory);
        if hr_failed(hr) {
            panic!("Failed to create DXGIFactory1, {:x}", hr)
        } else {
            ComPtr::from_raw(factory as *mut IDXGIFactory1)
        }
    }
}

fn get_adapter_outputs(adapter: &IDXGIAdapter1) -> Vec<ComPtr<IDXGIOutput>> {
    let mut outputs = Vec::new();
    for i in 0.. {
        unsafe {
            let mut output = ptr::null_mut();
            if hr_failed(adapter.EnumOutputs(i, &mut output)) || output.is_null() {
                break;
            } else {
                let mut out_desc = zeroed();
                (*output).GetDesc(&mut out_desc);
                if out_desc.AttachedToDesktop != 0 {
                    outputs.push(ComPtr::from_raw(output));
                } else {
                    // Skip detached outputs rather than hiding later attached outputs.
                    (*output).Release();
                    continue;
                }
            }
        }
    }
    outputs
}

#[derive(Clone)]
pub struct WinOutput {
    pub desc: DXGI_OUTPUT_DESC,
    /// HMONITOR stored as an integer so output records remain Send.
    pub monitor: isize,
}

#[derive(Clone)]
pub struct WinCtx {
    outputs: Vec<WinOutput>,
    union_rect: RECT,
}

impl WinCtx {
    pub fn new() -> WinCtx {
        let mut outputs: Vec<WinOutput> = Vec::new();
        let mut union: RECT = unsafe { mem::zeroed() };
        let mut union_initialized = false;
        unsafe {
            let factory = create_dxgi_factory_1();
            for adapter_index in 0.. {
                let mut adapter = ptr::null_mut();
                let hr = factory.EnumAdapters1(adapter_index, &mut adapter);
                if hr == DXGI_ERROR_NOT_FOUND || adapter.is_null() {
                    break;
                }
                if hr_failed(hr) {
                    continue;
                }
                let adp = ComPtr::from_raw(adapter as *mut IDXGIAdapter1);
                let adapter_outputs = get_adapter_outputs(&adp);
                for o in adapter_outputs {
                    let mut desc: DXGI_OUTPUT_DESC = zeroed();
                    if hr_failed(o.GetDesc(ptr::addr_of_mut!(desc))) {
                        continue;
                    }
                    if desc.AttachedToDesktop != 0 {
                        if !union_initialized {
                            union = desc.DesktopCoordinates;
                            union_initialized = true;
                        } else {
                            UnionRect(
                                ptr::addr_of_mut!(union),
                                ptr::addr_of!(union),
                                ptr::addr_of!(desc.DesktopCoordinates),
                            );
                        }
                        outputs.push(WinOutput {
                            monitor: desc.Monitor as isize,
                            desc,
                        });
                    }
                }
            }
        }
        WinCtx {
            outputs,
            union_rect: union,
        }
    }
    pub fn get_outputs(&self) -> &Vec<WinOutput> {
        &self.outputs
    }
    pub fn get_union_rect(&self) -> &RECT {
        &self.union_rect
    }
}

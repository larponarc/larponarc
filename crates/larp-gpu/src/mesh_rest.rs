//! The rest pipeline: Arc cards were reported (Darner) to hang when work is
//! recorded behind a bound mesh pipeline, so a plain vertex pipeline with an
//! empty root signature is bound after each mesh draw (`crate::arc`).

use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::s;

const SOURCE: &str = "float4 rest() : SV_Position { return float4(0, 0, 0, 1); }";

struct Rest {
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Rest {}
// SAFETY: as above.
unsafe impl Sync for Rest {}

fn make(device: &ID3D12Device) -> windows::core::Result<Rest> {
    let vs = crate::host::compile(SOURCE, s!("rest"), s!("vs_5_1"))?;
    let desc = D3D12_ROOT_SIGNATURE_DESC::default();
    // SAFETY: the descriptions and bytes live through the calls.
    unsafe {
        let mut blob: Option<ID3DBlob> = None;
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
        let blob = blob.ok_or_else(windows::core::Error::empty)?;
        let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
        let pipeline_desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            VS: D3D12_SHADER_BYTECODE { pShaderBytecode: vs.as_ptr().cast(), BytecodeLength: vs.len() },
            SampleMask: u32::MAX,
            RasterizerState: D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_NONE,
                DepthClipEnable: true.into(),
                ..Default::default()
            },
            PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_POINT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        let pipeline: ID3D12PipelineState = device.CreateGraphicsPipelineState(&pipeline_desc)?;
        Ok(Rest { root, pipeline })
    }
}

/// Binds the rest pipeline on the open `list`; false if there is none.
pub(crate) fn record(list: &ID3D12GraphicsCommandList) -> bool {
    static REST: OnceLock<Option<Rest>> = OnceLock::new();
    let Some(rest) = REST.get_or_init(|| {
        let host = crate::host::host()?;
        make(&host.device)
            .inspect_err(|e| tracing::warn!(error = %e, "Intel Arc: no rest pipeline; mesh pipelines stay bound"))
            .ok()
    }) else {
        return false;
    };
    // SAFETY: an open list; the objects live for the program.
    unsafe {
        list.SetGraphicsRootSignature(&rest.root);
        list.SetPipelineState(&rest.pipeline);
    }
    true
}

//! Minimal dynamic Vulkan 1.1/1.3 compute loader with zero external crates.
//!
//! On Windows, `vulkan-1.dll` is loaded exclusively from System32 using
//! `LOAD_LIBRARY_SEARCH_SYSTEM32` (never PATH or the working directory).
#![allow(clippy::too_many_arguments, dead_code)]

use super::queue::{Queue, Submission};
use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::{CStr, CString, c_char, c_void},
    ptr,
    sync::{
        Arc,
        atomic::{AtomicI32, Ordering},
    },
};

pub(crate) const VK_SUCCESS: i32 = 0;
pub(crate) const VK_BUFFER_USAGE_TRANSFER_SRC_BIT: u32 = 0x0000_0001;
pub(crate) const VK_BUFFER_USAGE_TRANSFER_DST_BIT: u32 = 0x0000_0002;
pub(crate) const VK_BUFFER_USAGE_STORAGE_BUFFER_BIT: u32 = 0x0000_0020;
pub(crate) const VK_BUFFER_USAGE_INDIRECT_BUFFER_BIT: u32 = 0x0000_0100;

const VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT: u32 = 0x01;
const VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT: u32 = 0x02;
const VK_MEMORY_PROPERTY_HOST_COHERENT_BIT: u32 = 0x04;
const VK_MEMORY_PROPERTY_HOST_CACHED_BIT: u32 = 0x08;

const VK_DESCRIPTOR_TYPE_STORAGE_BUFFER: u32 = 7;
const VK_SHADER_STAGE_COMPUTE_BIT: u32 = 0x20;
const VK_PIPELINE_BIND_POINT_COMPUTE: u32 = 1;
const VK_QUEUE_COMPUTE_BIT: u32 = 0x02;
const VK_WHOLE_SIZE: u64 = u64::MAX;

const VK_PIPELINE_STAGE_DRAW_INDIRECT_BIT: u32 = 0x0000_0002;
const VK_PIPELINE_STAGE_TRANSFER_BIT: u32 = 0x0000_1000;
const VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT: u32 = 0x0000_0800;
const VK_ACCESS_INDIRECT_COMMAND_READ_BIT: u32 = 0x0000_0001;
const VK_ACCESS_TRANSFER_READ_BIT: u32 = 0x0000_0800;
const VK_ACCESS_TRANSFER_WRITE_BIT: u32 = 0x0000_1000;
const VK_ACCESS_SHADER_READ_BIT: u32 = 0x0000_0020;
const VK_ACCESS_SHADER_WRITE_BIT: u32 = 0x0000_0040;

const VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU: u32 = 1;
const VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU: u32 = 2;
const VK_PHYSICAL_DEVICE_TYPE_VIRTUAL_GPU: u32 = 3;
const VK_PHYSICAL_DEVICE_TYPE_CPU: u32 = 4;

const VK_STRUCTURE_TYPE_APPLICATION_INFO: u32 = 0;
const VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO: u32 = 1;
const VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO: u32 = 2;
const VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO: u32 = 3;
const VK_STRUCTURE_TYPE_SUBMIT_INFO: u32 = 4;
const VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO: u32 = 5;
const VK_STRUCTURE_TYPE_FENCE_CREATE_INFO: u32 = 8;
const VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO: u32 = 12;
const VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO: u32 = 16;
const VK_STRUCTURE_TYPE_PIPELINE_CACHE_CREATE_INFO: u32 = 17;
const VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO: u32 = 18;
const VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO: u32 = 29;
const VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO: u32 = 30;
const VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO: u32 = 32;
const VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO: u32 = 33;
const VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO: u32 = 34;
const VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET: u32 = 35;
const VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO: u32 = 39;
const VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO: u32 = 40;
const VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO: u32 = 42;
const VK_STRUCTURE_TYPE_MEMORY_BARRIER: u32 = 46;
const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2: u32 = 1_000_059_001;
const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2: u32 = 1_000_059_000;
const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_PROPERTIES: u32 = 1_000_094_000;
const VK_SUBGROUP_FEATURE_ARITHMETIC_BIT: u32 = 0x0000_0004;
const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_FLOAT16_INT8_FEATURES: u32 = 1_000_082_000;
const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_16BIT_STORAGE_FEATURES: u32 = 1_000_083_000;
const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_MEMORY_MODEL_FEATURES: u32 = 1_000_211_000;
const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_SIZE_CONTROL_PROPERTIES: u32 = 1_000_225_000;
const VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_REQUIRED_SUBGROUP_SIZE_CREATE_INFO: u32 =
    1_000_225_001;
const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_SIZE_CONTROL_FEATURES: u32 = 1_000_225_002;
const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_COOPERATIVE_MATRIX_FEATURES_KHR: u32 = 1_000_506_000;
const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_COOPERATIVE_MATRIX_PROPERTIES_KHR: u32 = 1_000_506_001;

const VK_COMPONENT_TYPE_FLOAT16_KHR: u32 = 0;
const VK_COMPONENT_TYPE_FLOAT32_KHR: u32 = 1;
const VK_SCOPE_SUBGROUP_KHR: u32 = 3;

const NUM_BINDINGS: usize = 7;
pub(crate) const PUSH_CONST_BYTES: u32 = 64;

#[repr(C)]
struct VkApplicationInfo {
    s_type: u32,
    p_next: *const c_void,
    p_application_name: *const c_char,
    application_version: u32,
    p_engine_name: *const c_char,
    engine_version: u32,
    api_version: u32,
}

#[repr(C)]
struct VkInstanceCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    p_application_info: *const VkApplicationInfo,
    enabled_layer_count: u32,
    pp_enabled_layer_names: *const *const c_char,
    enabled_extension_count: u32,
    pp_enabled_extension_names: *const *const c_char,
}

#[repr(C)]
struct VkExtensionProperties {
    extension_name: [c_char; 256],
    spec_version: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkQueueFamilyProperties {
    queue_flags: u32,
    queue_count: u32,
    timestamp_valid_bits: u32,
    min_image_transfer_granularity: [u32; 3],
}

#[repr(C, align(8))]
struct VkPhysicalDeviceLimits {
    _head: [u32; 7],
    max_storage_buffer_range: u32,
    max_push_constants_size: u32,
    _mid: [u32; 45],
    max_compute_shared_memory_size: u32,
    _tail: [u32; 71],
}

const _: () = {
    assert!(std::mem::size_of::<VkPhysicalDeviceLimits>() == 504);
    assert!(std::mem::offset_of!(VkPhysicalDeviceLimits, max_storage_buffer_range) == 28);
    assert!(std::mem::offset_of!(VkPhysicalDeviceLimits, max_compute_shared_memory_size) == 216);
};

#[repr(C)]
struct VkPhysicalDeviceProperties {
    api_version: u32,
    driver_version: u32,
    vendor_id: u32,
    device_id: u32,
    device_type: u32,
    device_name: [c_char; 256],
    pipeline_cache_uuid: [u8; 16],
    limits: VkPhysicalDeviceLimits,
    _sparse_pad: [u32; 5],
}

#[repr(C)]
struct VkPhysicalDeviceProperties2 {
    s_type: u32,
    p_next: *mut c_void,
    properties: VkPhysicalDeviceProperties,
}

#[repr(C)]
struct VkSubgroupProperties {
    s_type: u32,
    p_next: *mut c_void,
    subgroup_size: u32,
    supported_stages: u32,
    supported_operations: u32,
    quad_operations_in_all_stages: u32,
}

#[repr(C)]
struct VkSubgroupSizeControlProperties {
    s_type: u32,
    p_next: *mut c_void,
    min_subgroup_size: u32,
    max_subgroup_size: u32,
    max_compute_workgroup_subgroups: u32,
    required_subgroup_size_stages: u32,
}

#[repr(C)]
struct VkCoopMatrixPropsKHR {
    s_type: u32,
    p_next: *mut c_void,
    m_size: u32,
    n_size: u32,
    k_size: u32,
    a_type: u32,
    b_type: u32,
    c_type: u32,
    result_type: u32,
    saturating_accumulation: u32,
    scope: u32,
}

#[repr(C)]
struct VkCoopMatrixFeaturesKHR {
    s_type: u32,
    p_next: *mut c_void,
    cooperative_matrix: u32,
    cooperative_matrix_robust_buffer_access: u32,
}

#[repr(C)]
struct Vk16BitStorageFeatures {
    s_type: u32,
    p_next: *mut c_void,
    storage_buffer_16bit_access: u32,
    uniform_and_storage_buffer_16bit_access: u32,
    storage_push_constant_16: u32,
    storage_input_output_16: u32,
}

#[repr(C)]
struct VkFloat16Int8Features {
    s_type: u32,
    p_next: *mut c_void,
    shader_float16: u32,
    shader_int8: u32,
}

#[repr(C)]
struct VkVulkanMemoryModelFeatures {
    s_type: u32,
    p_next: *mut c_void,
    vulkan_memory_model: u32,
    vulkan_memory_model_device_scope: u32,
    vulkan_memory_model_availability_visibility_chains: u32,
}

#[repr(C)]
struct VkSubgroupSizeControlFeatures {
    s_type: u32,
    p_next: *mut c_void,
    subgroup_size_control: u32,
    compute_full_subgroups: u32,
}

#[repr(C)]
struct VkPhysicalDeviceFeatures2 {
    s_type: u32,
    p_next: *mut c_void,
    features: [u32; 55],
}

#[repr(C)]
struct VkDeviceQueueCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    queue_family_index: u32,
    queue_count: u32,
    p_queue_priorities: *const f32,
}

#[repr(C)]
struct VkDeviceCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    queue_create_info_count: u32,
    p_queue_create_infos: *const VkDeviceQueueCreateInfo,
    enabled_layer_count: u32,
    pp_enabled_layer_names: *const *const c_char,
    enabled_extension_count: u32,
    pp_enabled_extension_names: *const *const c_char,
    p_enabled_features: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkMemoryType {
    property_flags: u32,
    heap_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkMemoryHeap {
    size: u64,
    flags: u32,
}

#[repr(C)]
struct VkPhysicalDeviceMemoryProperties {
    memory_type_count: u32,
    memory_types: [VkMemoryType; 32],
    memory_heap_count: u32,
    memory_heaps: [VkMemoryHeap; 16],
}

#[repr(C)]
struct VkBufferCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    size: u64,
    usage: u32,
    sharing_mode: u32,
    queue_family_index_count: u32,
    p_queue_family_indices: *const u32,
}

#[repr(C)]
struct VkMemoryRequirements {
    size: u64,
    alignment: u64,
    memory_type_bits: u32,
}

#[repr(C)]
struct VkMemoryAllocateInfo {
    s_type: u32,
    p_next: *const c_void,
    allocation_size: u64,
    memory_type_index: u32,
}

#[repr(C)]
struct VkShaderModuleCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    code_size: usize,
    p_code: *const u32,
}

#[repr(C)]
struct VkPipelineCacheCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    initial_data_size: usize,
    p_initial_data: *const c_void,
}

#[repr(C)]
struct VkDescriptorSetLayoutBinding {
    binding: u32,
    descriptor_type: u32,
    descriptor_count: u32,
    stage_flags: u32,
    p_immutable_samplers: *const c_void,
}

#[repr(C)]
struct VkDescriptorSetLayoutCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    binding_count: u32,
    p_bindings: *const VkDescriptorSetLayoutBinding,
}

#[repr(C)]
struct VkPushConstantRange {
    stage_flags: u32,
    offset: u32,
    size: u32,
}

#[repr(C)]
struct VkPipelineLayoutCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    set_layout_count: u32,
    p_set_layouts: *const u64,
    push_constant_range_count: u32,
    p_push_constant_ranges: *const VkPushConstantRange,
}

#[repr(C)]
struct VkPipelineShaderStageCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    stage: u32,
    module: u64,
    p_name: *const c_char,
    p_specialization_info: *const c_void,
}

#[repr(C)]
struct VkRequiredSubgroupSizeCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    required_subgroup_size: u32,
}

#[repr(C)]
struct VkComputePipelineCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    stage: VkPipelineShaderStageCreateInfo,
    layout: u64,
    base_pipeline_handle: u64,
    base_pipeline_index: i32,
}

#[repr(C)]
struct VkDescriptorPoolSize {
    typ: u32,
    descriptor_count: u32,
}

#[repr(C)]
struct VkDescriptorPoolCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    max_sets: u32,
    pool_size_count: u32,
    p_pool_sizes: *const VkDescriptorPoolSize,
}

#[repr(C)]
struct VkDescriptorSetAllocateInfo {
    s_type: u32,
    p_next: *const c_void,
    descriptor_pool: u64,
    descriptor_set_count: u32,
    p_set_layouts: *const u64,
}

#[repr(C)]
struct VkDescriptorBufferInfo {
    buffer: u64,
    offset: u64,
    range: u64,
}

#[repr(C)]
struct VkWriteDescriptorSet {
    s_type: u32,
    p_next: *const c_void,
    dst_set: u64,
    dst_binding: u32,
    dst_array_element: u32,
    descriptor_count: u32,
    descriptor_type: u32,
    p_image_info: *const c_void,
    p_buffer_info: *const VkDescriptorBufferInfo,
    p_texel_buffer_view: *const c_void,
}

#[repr(C)]
struct VkCommandPoolCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    queue_family_index: u32,
}

#[repr(C)]
struct VkCommandBufferAllocateInfo {
    s_type: u32,
    p_next: *const c_void,
    command_pool: u64,
    level: u32,
    command_buffer_count: u32,
}

#[repr(C)]
struct VkCommandBufferBeginInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    p_inheritance_info: *const c_void,
}

#[repr(C)]
struct VkFenceCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
}

#[repr(C)]
struct VkMemoryBarrier {
    s_type: u32,
    p_next: *const c_void,
    src_access_mask: u32,
    dst_access_mask: u32,
}

#[repr(C)]
struct VkBufferCopy {
    src_offset: u64,
    dst_offset: u64,
    size: u64,
}

#[repr(C)]
struct VkSubmitInfo {
    s_type: u32,
    p_next: *const c_void,
    wait_semaphore_count: u32,
    p_wait_semaphores: *const u64,
    p_wait_dst_stage_mask: *const u32,
    command_buffer_count: u32,
    p_command_buffers: *const *mut c_void,
    signal_semaphore_count: u32,
    p_signal_semaphores: *const u64,
}

struct Library {
    #[cfg(all(windows, target_arch = "x86_64"))]
    _handle: isize,
    get_instance_proc_addr: unsafe extern "system" fn(
        *mut c_void,
        *const c_char,
    ) -> Option<unsafe extern "system" fn()>,
}

impl Library {
    fn open() -> Result<Self> {
        #[cfg(all(windows, target_arch = "x86_64"))]
        {
            use windows_sys::Win32::System::LibraryLoader::{
                GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
            };
            let name: Vec<u16> = "vulkan-1.dll\0".encode_utf16().collect();
            // SAFETY: System32-only search policy prevents DLL hijacking.
            let handle = unsafe {
                LoadLibraryExW(name.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32)
            };
            ensure!(!handle.is_null(), "未找到系统 Vulkan 驱动 (vulkan-1.dll)");
            // SAFETY: `handle` is valid and `vkGetInstanceProcAddr` is NUL-terminated.
            let proc = unsafe { GetProcAddress(handle, c"vkGetInstanceProcAddr".as_ptr().cast()) }
                .context("vulkan-1.dll 缺少 vkGetInstanceProcAddr")?;
            type FnGetInstProc = unsafe extern "system" fn(
                *mut c_void,
                *const c_char,
            )
                -> Option<unsafe extern "system" fn()>;
            let get_instance_proc_addr: FnGetInstProc = unsafe {
                std::mem::transmute::<unsafe extern "system" fn() -> isize, FnGetInstProc>(proc)
            };
            Ok(Self {
                _handle: handle as isize,
                get_instance_proc_addr,
            })
        }
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        {
            bail!("当前平台尚未启用动态 Vulkan 推理后端，请选择 RTen 或专用 CPU")
        }
    }

    unsafe fn inst_fn<T: Copy>(&self, instance: *mut c_void, name: &CStr) -> Result<T> {
        let p = unsafe { (self.get_instance_proc_addr)(instance, name.as_ptr()) }
            .with_context(|| format!("Vulkan 缺少符号 {}", name.to_string_lossy()))?;
        Ok(unsafe { std::mem::transmute_copy(&p) })
    }
}

type FnCreateInstance =
    unsafe extern "system" fn(*const VkInstanceCreateInfo, *const c_void, *mut *mut c_void) -> i32;
type FnDestroyInstance = unsafe extern "system" fn(*mut c_void, *const c_void);
type FnEnumPhys = unsafe extern "system" fn(*mut c_void, *mut u32, *mut *mut c_void) -> i32;
type FnEnumDevExt = unsafe extern "system" fn(
    *mut c_void,
    *const c_char,
    *mut u32,
    *mut VkExtensionProperties,
) -> i32;
type FnGetQueueProps =
    unsafe extern "system" fn(*mut c_void, *mut u32, *mut VkQueueFamilyProperties);
type FnGetPhysProps2 = unsafe extern "system" fn(*mut c_void, *mut VkPhysicalDeviceProperties2);
type FnGetPhysFeats2 = unsafe extern "system" fn(*mut c_void, *mut VkPhysicalDeviceFeatures2);
type FnGetPhysMemProps =
    unsafe extern "system" fn(*mut c_void, *mut VkPhysicalDeviceMemoryProperties);
type FnGetCoopProps =
    unsafe extern "system" fn(*mut c_void, *mut u32, *mut VkCoopMatrixPropsKHR) -> i32;
type FnCreateDevice = unsafe extern "system" fn(
    *mut c_void,
    *const VkDeviceCreateInfo,
    *const c_void,
    *mut *mut c_void,
) -> i32;
type FnGetDevProc =
    unsafe extern "system" fn(*mut c_void, *const c_char) -> Option<unsafe extern "system" fn()>;

type FnDestroyDevice = unsafe extern "system" fn(*mut c_void, *const c_void);
type FnGetDeviceQueue = unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void);
type FnCreateBuffer = unsafe extern "system" fn(
    *mut c_void,
    *const VkBufferCreateInfo,
    *const c_void,
    *mut u64,
) -> i32;
type FnDestroyBuffer = unsafe extern "system" fn(*mut c_void, u64, *const c_void);
type FnGetBufMemReq = unsafe extern "system" fn(*mut c_void, u64, *mut VkMemoryRequirements);
type FnAllocMem = unsafe extern "system" fn(
    *mut c_void,
    *const VkMemoryAllocateInfo,
    *const c_void,
    *mut u64,
) -> i32;
type FnFreeMem = unsafe extern "system" fn(*mut c_void, u64, *const c_void);
type FnBindBufMem = unsafe extern "system" fn(*mut c_void, u64, u64, u64) -> i32;
type FnMapMem = unsafe extern "system" fn(*mut c_void, u64, u64, u64, u32, *mut *mut c_void) -> i32;
type FnUnmapMem = unsafe extern "system" fn(*mut c_void, u64);
type FnCreateShader = unsafe extern "system" fn(
    *mut c_void,
    *const VkShaderModuleCreateInfo,
    *const c_void,
    *mut u64,
) -> i32;
type FnDestroyShader = unsafe extern "system" fn(*mut c_void, u64, *const c_void);
type FnCreatePipeCache = unsafe extern "system" fn(
    *mut c_void,
    *const VkPipelineCacheCreateInfo,
    *const c_void,
    *mut u64,
) -> i32;
type FnDestroyPipeCache = unsafe extern "system" fn(*mut c_void, u64, *const c_void);
type FnGetPipeCacheData =
    unsafe extern "system" fn(*mut c_void, u64, *mut usize, *mut c_void) -> i32;
type FnCreateDsl = unsafe extern "system" fn(
    *mut c_void,
    *const VkDescriptorSetLayoutCreateInfo,
    *const c_void,
    *mut u64,
) -> i32;
type FnDestroyDsl = unsafe extern "system" fn(*mut c_void, u64, *const c_void);
type FnCreatePipeLayout = unsafe extern "system" fn(
    *mut c_void,
    *const VkPipelineLayoutCreateInfo,
    *const c_void,
    *mut u64,
) -> i32;
type FnDestroyPipeLayout = unsafe extern "system" fn(*mut c_void, u64, *const c_void);
type FnCreateComputePipes = unsafe extern "system" fn(
    *mut c_void,
    u64,
    u32,
    *const VkComputePipelineCreateInfo,
    *const c_void,
    *mut u64,
) -> i32;
type FnDestroyPipe = unsafe extern "system" fn(*mut c_void, u64, *const c_void);
type FnCreateDescPool = unsafe extern "system" fn(
    *mut c_void,
    *const VkDescriptorPoolCreateInfo,
    *const c_void,
    *mut u64,
) -> i32;
type FnDestroyDescPool = unsafe extern "system" fn(*mut c_void, u64, *const c_void);
type FnAllocDescSets =
    unsafe extern "system" fn(*mut c_void, *const VkDescriptorSetAllocateInfo, *mut u64) -> i32;
type FnUpdateDescSets =
    unsafe extern "system" fn(*mut c_void, u32, *const VkWriteDescriptorSet, u32, *const c_void);
type FnCreateCmdPool = unsafe extern "system" fn(
    *mut c_void,
    *const VkCommandPoolCreateInfo,
    *const c_void,
    *mut u64,
) -> i32;
type FnDestroyCmdPool = unsafe extern "system" fn(*mut c_void, u64, *const c_void);
type FnAllocCmdBufs = unsafe extern "system" fn(
    *mut c_void,
    *const VkCommandBufferAllocateInfo,
    *mut *mut c_void,
) -> i32;
type FnResetCmdBuf = unsafe extern "system" fn(*mut c_void, u32) -> i32;
type FnBeginCmdBuf = unsafe extern "system" fn(*mut c_void, *const VkCommandBufferBeginInfo) -> i32;
type FnEndCmdBuf = unsafe extern "system" fn(*mut c_void) -> i32;
type FnCmdBindPipe = unsafe extern "system" fn(*mut c_void, u32, u64);
type FnCmdBindDescSets =
    unsafe extern "system" fn(*mut c_void, u32, u64, u32, u32, *const u64, u32, *const u32);
type FnCmdPushConst = unsafe extern "system" fn(*mut c_void, u64, u32, u32, u32, *const c_void);
type FnCmdDispatch = unsafe extern "system" fn(*mut c_void, u32, u32, u32);
type FnCmdDispatchIndirect = unsafe extern "system" fn(*mut c_void, u64, u64);
type FnCmdBarrier = unsafe extern "system" fn(
    *mut c_void,
    u32,
    u32,
    u32,
    u32,
    *const VkMemoryBarrier,
    u32,
    *const c_void,
    u32,
    *const c_void,
);
type FnCmdCopyBuf = unsafe extern "system" fn(*mut c_void, u64, u64, u32, *const VkBufferCopy);
type FnCreateFence = unsafe extern "system" fn(
    *mut c_void,
    *const VkFenceCreateInfo,
    *const c_void,
    *mut u64,
) -> i32;
type FnDestroyFence = unsafe extern "system" fn(*mut c_void, u64, *const c_void);
type FnResetFences = unsafe extern "system" fn(*mut c_void, u32, *const u64) -> i32;
type FnWaitForFences = unsafe extern "system" fn(*mut c_void, u32, *const u64, u32, u64) -> i32;
type FnQueueSubmit = unsafe extern "system" fn(*mut c_void, u32, *const VkSubmitInfo, u64) -> i32;
type FnQueueWaitIdle = unsafe extern "system" fn(*mut c_void) -> i32;

struct DevFns {
    destroy_device: FnDestroyDevice,
    get_device_queue: FnGetDeviceQueue,
    create_buffer: FnCreateBuffer,
    destroy_buffer: FnDestroyBuffer,
    get_buf_mem_req: FnGetBufMemReq,
    alloc_mem: FnAllocMem,
    free_mem: FnFreeMem,
    bind_buf_mem: FnBindBufMem,
    map_mem: FnMapMem,
    unmap_mem: FnUnmapMem,
    create_shader: FnCreateShader,
    destroy_shader: FnDestroyShader,
    create_pipe_cache: FnCreatePipeCache,
    destroy_pipe_cache: FnDestroyPipeCache,
    get_pipe_cache_data: FnGetPipeCacheData,
    create_dsl: FnCreateDsl,
    destroy_dsl: FnDestroyDsl,
    create_pipe_layout: FnCreatePipeLayout,
    destroy_pipe_layout: FnDestroyPipeLayout,
    create_compute_pipes: FnCreateComputePipes,
    destroy_pipe: FnDestroyPipe,
    create_desc_pool: FnCreateDescPool,
    destroy_desc_pool: FnDestroyDescPool,
    alloc_desc_sets: FnAllocDescSets,
    update_desc_sets: FnUpdateDescSets,
    create_cmd_pool: FnCreateCmdPool,
    destroy_cmd_pool: FnDestroyCmdPool,
    alloc_cmd_bufs: FnAllocCmdBufs,
    reset_cmd_buf: FnResetCmdBuf,
    begin_cmd_buf: FnBeginCmdBuf,
    end_cmd_buf: FnEndCmdBuf,
    cmd_bind_pipe: FnCmdBindPipe,
    cmd_bind_desc_sets: FnCmdBindDescSets,
    cmd_push_const: FnCmdPushConst,
    cmd_dispatch: FnCmdDispatch,
    cmd_dispatch_indirect: FnCmdDispatchIndirect,
    cmd_barrier: FnCmdBarrier,
    cmd_copy_buf: FnCmdCopyBuf,
    create_fence: FnCreateFence,
    destroy_fence: FnDestroyFence,
    reset_fences: FnResetFences,
    wait_for_fences: FnWaitForFences,
    queue_submit: FnQueueSubmit,
    queue_wait_idle: FnQueueWaitIdle,
}

impl DevFns {
    unsafe fn load(get_dpa: FnGetDevProc, device: *mut c_void) -> Result<Self> {
        unsafe fn f<T: Copy>(get_dpa: FnGetDevProc, dev: *mut c_void, name: &CStr) -> Result<T> {
            let p = unsafe { get_dpa(dev, name.as_ptr()) }
                .with_context(|| format!("Vulkan 设备缺少符号 {}", name.to_string_lossy()))?;
            Ok(unsafe { std::mem::transmute_copy(&p) })
        }
        unsafe {
            Ok(Self {
                destroy_device: f(get_dpa, device, c"vkDestroyDevice")?,
                get_device_queue: f(get_dpa, device, c"vkGetDeviceQueue")?,
                create_buffer: f(get_dpa, device, c"vkCreateBuffer")?,
                destroy_buffer: f(get_dpa, device, c"vkDestroyBuffer")?,
                get_buf_mem_req: f(get_dpa, device, c"vkGetBufferMemoryRequirements")?,
                alloc_mem: f(get_dpa, device, c"vkAllocateMemory")?,
                free_mem: f(get_dpa, device, c"vkFreeMemory")?,
                bind_buf_mem: f(get_dpa, device, c"vkBindBufferMemory")?,
                map_mem: f(get_dpa, device, c"vkMapMemory")?,
                unmap_mem: f(get_dpa, device, c"vkUnmapMemory")?,
                create_shader: f(get_dpa, device, c"vkCreateShaderModule")?,
                destroy_shader: f(get_dpa, device, c"vkDestroyShaderModule")?,
                create_pipe_cache: f(get_dpa, device, c"vkCreatePipelineCache")?,
                destroy_pipe_cache: f(get_dpa, device, c"vkDestroyPipelineCache")?,
                get_pipe_cache_data: f(get_dpa, device, c"vkGetPipelineCacheData")?,
                create_dsl: f(get_dpa, device, c"vkCreateDescriptorSetLayout")?,
                destroy_dsl: f(get_dpa, device, c"vkDestroyDescriptorSetLayout")?,
                create_pipe_layout: f(get_dpa, device, c"vkCreatePipelineLayout")?,
                destroy_pipe_layout: f(get_dpa, device, c"vkDestroyPipelineLayout")?,
                create_compute_pipes: f(get_dpa, device, c"vkCreateComputePipelines")?,
                destroy_pipe: f(get_dpa, device, c"vkDestroyPipeline")?,
                create_desc_pool: f(get_dpa, device, c"vkCreateDescriptorPool")?,
                destroy_desc_pool: f(get_dpa, device, c"vkDestroyDescriptorPool")?,
                alloc_desc_sets: f(get_dpa, device, c"vkAllocateDescriptorSets")?,
                update_desc_sets: f(get_dpa, device, c"vkUpdateDescriptorSets")?,
                create_cmd_pool: f(get_dpa, device, c"vkCreateCommandPool")?,
                destroy_cmd_pool: f(get_dpa, device, c"vkDestroyCommandPool")?,
                alloc_cmd_bufs: f(get_dpa, device, c"vkAllocateCommandBuffers")?,
                reset_cmd_buf: f(get_dpa, device, c"vkResetCommandBuffer")?,
                begin_cmd_buf: f(get_dpa, device, c"vkBeginCommandBuffer")?,
                end_cmd_buf: f(get_dpa, device, c"vkEndCommandBuffer")?,
                cmd_bind_pipe: f(get_dpa, device, c"vkCmdBindPipeline")?,
                cmd_bind_desc_sets: f(get_dpa, device, c"vkCmdBindDescriptorSets")?,
                cmd_push_const: f(get_dpa, device, c"vkCmdPushConstants")?,
                cmd_dispatch: f(get_dpa, device, c"vkCmdDispatch")?,
                cmd_dispatch_indirect: f(get_dpa, device, c"vkCmdDispatchIndirect")?,
                cmd_barrier: f(get_dpa, device, c"vkCmdPipelineBarrier")?,
                cmd_copy_buf: f(get_dpa, device, c"vkCmdCopyBuffer")?,
                create_fence: f(get_dpa, device, c"vkCreateFence")?,
                destroy_fence: f(get_dpa, device, c"vkDestroyFence")?,
                reset_fences: f(get_dpa, device, c"vkResetFences")?,
                wait_for_fences: f(get_dpa, device, c"vkWaitForFences")?,
                queue_submit: f(get_dpa, device, c"vkQueueSubmit")?,
                queue_wait_idle: f(get_dpa, device, c"vkQueueWaitIdle")?,
            })
        }
    }
}

pub(crate) struct Buffer {
    pub(super) handle: u64,
    pub(super) mem: u64,
    pub(super) size: u64,
    pub(super) mapped: *mut u8,
    ctx: Arc<ContextInner>,
}

// SAFETY: Access is serialized through `&mut GpuEncoder` (single worker thread).
unsafe impl Send for Buffer {}

impl Buffer {
    pub(crate) fn mapped_slice_mut(&mut self) -> &mut [u8] {
        assert!(!self.mapped.is_null(), "buffer is not host-mapped");
        // SAFETY: buffer memory stays mapped for the lifetime of `Buffer`.
        unsafe { std::slice::from_raw_parts_mut(self.mapped, self.size as usize) }
    }

    pub(crate) fn mapped_slice(&self) -> &[u8] {
        assert!(!self.mapped.is_null(), "buffer is not host-mapped");
        unsafe { std::slice::from_raw_parts(self.mapped, self.size as usize) }
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe {
            if !self.mapped.is_null() {
                (self.ctx.fns.unmap_mem)(self.ctx.device, self.mem);
            }
            (self.ctx.fns.destroy_buffer)(self.ctx.device, self.handle, ptr::null());
            (self.ctx.fns.free_mem)(self.ctx.device, self.mem, ptr::null());
        }
    }
}

pub(super) struct ContextInner {
    _lib: Library,
    instance: *mut c_void,
    destroy_instance: FnDestroyInstance,
    device: *mut c_void,
    queue: *mut c_void,
    drain_error: AtomicI32,
    fns: DevFns,
    mem_props: VkPhysicalDeviceMemoryProperties,
    pipe_cache: u64,
    dsl: u64,
    pipe_layout: u64,
    desc_pool: u64,
    desc_sets: [u64; 2],
    cmd_pool: u64,
    cmd_bufs: [*mut c_void; 2],
    cmd_copy: [*mut c_void; 2],
    fences: [u64; 2],
    pub(super) coop_mat: bool,
    pub(super) subgroup_arith: bool,
    pub(super) max_storage_buffer_range: u64,
    pub(super) device_local_bytes: u64,
    pub(super) device_name: String,
    cache_profile: String,
    vendor_id: u32,
    device_id: u32,
    pipeline_cache_uuid: [u8; 16],
}

// SAFETY: Only owned by one `GpuEncoder` on the single inference worker thread.
unsafe impl Send for ContextInner {}

impl Drop for ContextInner {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.fns.queue_wait_idle)(self.queue);
            for fence in self.fences {
                (self.fns.destroy_fence)(self.device, fence, ptr::null());
            }
            (self.fns.destroy_cmd_pool)(self.device, self.cmd_pool, ptr::null());
            (self.fns.destroy_desc_pool)(self.device, self.desc_pool, ptr::null());
            (self.fns.destroy_pipe_layout)(self.device, self.pipe_layout, ptr::null());
            (self.fns.destroy_dsl)(self.device, self.dsl, ptr::null());
            if self.pipe_cache != 0 {
                (self.fns.destroy_pipe_cache)(self.device, self.pipe_cache, ptr::null());
            }
            (self.fns.destroy_device)(self.device, ptr::null());
            (self.destroy_instance)(self.instance, ptr::null());
        }
    }
}

#[derive(Clone)]
pub(crate) struct VkContext {
    inner: Arc<ContextInner>,
}

// SAFETY: `Device::open()` constructs `VkContext` with refcount 1 and moves it
// once across `thread::scope::join` to the single inference worker thread.
unsafe impl Send for VkContext {}

pub(crate) struct Pipeline {
    pub(super) handle: u64,
    ctx: Arc<ContextInner>,
}

unsafe impl Send for Pipeline {}

impl Drop for Pipeline {
    fn drop(&mut self) {
        unsafe {
            (self.ctx.fns.destroy_pipe)(self.ctx.device, self.handle, ptr::null());
        }
    }
}

fn cstr_array(buf: &[c_char]) -> String {
    let bytes: Vec<u8> = buf
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn find_mem_type(
    props: &VkPhysicalDeviceMemoryProperties,
    type_bits: u32,
    required: u32,
    preferred: u32,
    avoid: u32,
) -> Option<u32> {
    let count = props.memory_type_count.min(32);
    // Pass 1: required + preferred & !avoid
    for i in 0..count {
        let f = props.memory_types[i as usize].property_flags;
        if (type_bits & (1 << i)) != 0
            && (f & required) == required
            && (f & preferred) == preferred
            && (f & avoid) == 0
        {
            return Some(i);
        }
    }
    // Pass 2: required + preferred
    for i in 0..count {
        let f = props.memory_types[i as usize].property_flags;
        if (type_bits & (1 << i)) != 0 && (f & required) == required && (f & preferred) == preferred
        {
            return Some(i);
        }
    }
    // Pass 3: required & !avoid
    for i in 0..count {
        let f = props.memory_types[i as usize].property_flags;
        if (type_bits & (1 << i)) != 0 && (f & required) == required && (f & avoid) == 0 {
            return Some(i);
        }
    }
    // Pass 4: required only
    for i in 0..count {
        let f = props.memory_types[i as usize].property_flags;
        if (type_bits & (1 << i)) != 0 && (f & required) == required {
            return Some(i);
        }
    }
    None
}

fn vk_make_version(major: u32, minor: u32, patch: u32) -> u32 {
    (major << 22) | (minor << 12) | patch
}

impl VkContext {
    pub(crate) fn create() -> Result<Self> {
        let lib = Library::open()?;
        let create_instance: FnCreateInstance =
            unsafe { lib.inst_fn(ptr::null_mut(), c"vkCreateInstance")? };
        let app_name = c"TextFlow";
        let mut api_version = vk_make_version(1, 3, 0);
        let mut instance: *mut c_void = ptr::null_mut();
        for try_ver in [vk_make_version(1, 3, 0), vk_make_version(1, 1, 0)] {
            api_version = try_ver;
            let app = VkApplicationInfo {
                s_type: VK_STRUCTURE_TYPE_APPLICATION_INFO,
                p_next: ptr::null(),
                p_application_name: app_name.as_ptr(),
                application_version: 1,
                p_engine_name: app_name.as_ptr(),
                engine_version: 1,
                api_version,
            };
            let ci = VkInstanceCreateInfo {
                s_type: VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                p_application_info: &app,
                enabled_layer_count: 0,
                pp_enabled_layer_names: ptr::null(),
                enabled_extension_count: 0,
                pp_enabled_extension_names: ptr::null(),
            };
            let rc = unsafe { create_instance(&ci, ptr::null(), &mut instance) };
            if rc == VK_SUCCESS {
                break;
            }
            instance = ptr::null_mut();
        }
        ensure!(!instance.is_null(), "无法初始化 Vulkan 实例");

        let destroy_instance: FnDestroyInstance =
            unsafe { lib.inst_fn(instance, c"vkDestroyInstance")? };
        let enum_phys: FnEnumPhys =
            unsafe { lib.inst_fn(instance, c"vkEnumeratePhysicalDevices")? };
        let enum_dev_ext: FnEnumDevExt =
            unsafe { lib.inst_fn(instance, c"vkEnumerateDeviceExtensionProperties")? };
        let get_queue_props: FnGetQueueProps =
            unsafe { lib.inst_fn(instance, c"vkGetPhysicalDeviceQueueFamilyProperties")? };
        let get_props2: FnGetPhysProps2 =
            unsafe { lib.inst_fn(instance, c"vkGetPhysicalDeviceProperties2")? };
        let get_feats2: FnGetPhysFeats2 =
            unsafe { lib.inst_fn(instance, c"vkGetPhysicalDeviceFeatures2")? };
        let get_mem_props: FnGetPhysMemProps =
            unsafe { lib.inst_fn(instance, c"vkGetPhysicalDeviceMemoryProperties")? };
        let create_device: FnCreateDevice = unsafe { lib.inst_fn(instance, c"vkCreateDevice")? };
        let get_dpa: FnGetDevProc = unsafe { lib.inst_fn(instance, c"vkGetDeviceProcAddr")? };
        let get_coop_props: Option<FnGetCoopProps> = unsafe {
            lib.inst_fn(
                instance,
                c"vkGetPhysicalDeviceCooperativeMatrixPropertiesKHR",
            )
            .ok()
        };

        let mut dev_count = 0u32;
        let rc = unsafe { enum_phys(instance, &mut dev_count, ptr::null_mut()) };
        if rc != VK_SUCCESS || dev_count == 0 {
            unsafe { destroy_instance(instance, ptr::null()) };
            bail!("未检测到可用的 Vulkan GPU 设备");
        }
        let mut pdevs = vec![ptr::null_mut(); dev_count as usize];
        let rc = unsafe { enum_phys(instance, &mut dev_count, pdevs.as_mut_ptr()) };
        if rc != VK_SUCCESS {
            unsafe { destroy_instance(instance, ptr::null()) };
            bail!("枚举 Vulkan GPU 设备失败 ({rc})");
        }

        struct Candidate {
            score: i32,
            device: *mut c_void,
            queue: u32,
            coop_mat: bool,
            subgroup_arith: bool,
            compute_full_subgroups: bool,
            max_storage_buffer_range: u64,
            max_compute_shared_memory_size: u32,
            device_local_bytes: u64,
            device_name: String,
            cache_profile: String,
            vendor_id: u32,
            device_id: u32,
            pipeline_cache_uuid: [u8; 16],
        }
        let allow_software =
            std::env::var_os("TEXTFLOW_GPU_ALLOW_SOFTWARE").is_some_and(|v| v == "1");
        let mut best: Option<Candidate> = None;
        for &pdev in &pdevs {
            let mut qcount = 0u32;
            unsafe { get_queue_props(pdev, &mut qcount, ptr::null_mut()) };
            if qcount == 0 {
                continue;
            }
            let mut qprops = vec![
                VkQueueFamilyProperties {
                    queue_flags: 0,
                    queue_count: 0,
                    timestamp_valid_bits: 0,
                    min_image_transfer_granularity: [0; 3],
                };
                qcount as usize
            ];
            unsafe { get_queue_props(pdev, &mut qcount, qprops.as_mut_ptr()) };
            let Some((qfi, _)) = qprops
                .iter()
                .enumerate()
                .find(|(_, q)| q.queue_count > 0 && (q.queue_flags & VK_QUEUE_COMPUTE_BIT) != 0)
            else {
                continue;
            };

            let mut sub_props = VkSubgroupSizeControlProperties {
                s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_SIZE_CONTROL_PROPERTIES,
                p_next: ptr::null_mut(),
                min_subgroup_size: 0,
                max_subgroup_size: 0,
                max_compute_workgroup_subgroups: 0,
                required_subgroup_size_stages: 0,
            };
            let mut sg_ops = VkSubgroupProperties {
                s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_PROPERTIES,
                p_next: (&raw mut sub_props).cast(),
                subgroup_size: 0,
                supported_stages: 0,
                supported_operations: 0,
                quad_operations_in_all_stages: 0,
            };
            let mut props2 = VkPhysicalDeviceProperties2 {
                s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2,
                p_next: (&raw mut sg_ops).cast(),
                properties: unsafe { std::mem::zeroed() },
            };
            unsafe { get_props2(pdev, &mut props2) };
            let name = cstr_array(&props2.properties.device_name);
            if props2.properties.device_type == VK_PHYSICAL_DEVICE_TYPE_CPU && !allow_software {
                continue;
            }
            let max_storage_buffer_range =
                u64::from(props2.properties.limits.max_storage_buffer_range);
            let max_compute_shared_memory_size =
                props2.properties.limits.max_compute_shared_memory_size;
            let has_sg_arith = (sg_ops.supported_stages & VK_SHADER_STAGE_COMPUTE_BIT) != 0
                && (sg_ops.supported_operations & VK_SUBGROUP_FEATURE_ARITHMETIC_BIT) != 0;
            let mut mprops: VkPhysicalDeviceMemoryProperties = unsafe { std::mem::zeroed() };
            unsafe { get_mem_props(pdev, &mut mprops) };
            let device_local_bytes: u64 = mprops.memory_heaps
                [..mprops.memory_heap_count.min(16) as usize]
                .iter()
                .filter(|h| (h.flags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT) != 0)
                .map(|h| h.size)
                .sum();

            let mut score = match props2.properties.device_type {
                VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU => 1000,
                VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU => 100,
                VK_PHYSICAL_DEVICE_TYPE_VIRTUAL_GPU => 10,
                _ => 1,
            };

            let force_tiled =
                std::env::var_os("TEXTFLOW_GPU_FORCE_TILED").is_some_and(|v| v == "1");
            let has_wave32 = sub_props.min_subgroup_size <= 32
                && sub_props.max_subgroup_size >= 32
                && (sub_props.required_subgroup_size_stages & VK_SHADER_STAGE_COMPUTE_BIT) != 0;
            let mut coop_ok = false;
            let mut compute_full_subgroups = false;
            if !force_tiled
                && api_version >= vk_make_version(1, 3, 0)
                && props2.properties.api_version >= vk_make_version(1, 3, 0)
                && max_compute_shared_memory_size >= 26 * 1024
                && let Some(coop_fn) = get_coop_props
            {
                let mut ecount = 0u32;
                let _ = unsafe { enum_dev_ext(pdev, ptr::null(), &mut ecount, ptr::null_mut()) };
                let mut exts = Vec::with_capacity(ecount as usize);
                if ecount > 0 {
                    exts.resize_with(ecount as usize, || unsafe { std::mem::zeroed() });
                    let _ =
                        unsafe { enum_dev_ext(pdev, ptr::null(), &mut ecount, exts.as_mut_ptr()) };
                }
                let has_coop_ext = exts
                    .iter()
                    .any(|e| cstr_array(&e.extension_name) == "VK_KHR_cooperative_matrix");
                if has_coop_ext && has_wave32 {
                    let mut f_ssc = VkSubgroupSizeControlFeatures {
                        s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_SIZE_CONTROL_FEATURES,
                        p_next: ptr::null_mut(),
                        subgroup_size_control: 0,
                        compute_full_subgroups: 0,
                    };
                    let mut f_vmm = VkVulkanMemoryModelFeatures {
                        s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_MEMORY_MODEL_FEATURES,
                        p_next: (&raw mut f_ssc).cast(),
                        vulkan_memory_model: 0,
                        vulkan_memory_model_device_scope: 0,
                        vulkan_memory_model_availability_visibility_chains: 0,
                    };
                    let mut f_f16 = VkFloat16Int8Features {
                        s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_FLOAT16_INT8_FEATURES,
                        p_next: (&raw mut f_vmm).cast(),
                        shader_float16: 0,
                        shader_int8: 0,
                    };
                    let mut f_16b = Vk16BitStorageFeatures {
                        s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_16BIT_STORAGE_FEATURES,
                        p_next: (&raw mut f_f16).cast(),
                        storage_buffer_16bit_access: 0,
                        uniform_and_storage_buffer_16bit_access: 0,
                        storage_push_constant_16: 0,
                        storage_input_output_16: 0,
                    };
                    let mut f_coop = VkCoopMatrixFeaturesKHR {
                        s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_COOPERATIVE_MATRIX_FEATURES_KHR,
                        p_next: (&raw mut f_16b).cast(),
                        cooperative_matrix: 0,
                        cooperative_matrix_robust_buffer_access: 0,
                    };
                    let mut feats2 = VkPhysicalDeviceFeatures2 {
                        s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2,
                        p_next: (&raw mut f_coop).cast(),
                        features: [0; 55],
                    };
                    unsafe { get_feats2(pdev, &mut feats2) };
                    let feat_ok = f_coop.cooperative_matrix != 0
                        && f_16b.storage_buffer_16bit_access != 0
                        && f_16b.uniform_and_storage_buffer_16bit_access != 0
                        && f_f16.shader_float16 != 0
                        && f_vmm.vulkan_memory_model != 0
                        && f_vmm.vulkan_memory_model_device_scope != 0
                        && f_ssc.subgroup_size_control != 0;
                    compute_full_subgroups = f_ssc.compute_full_subgroups != 0;
                    if feat_ok {
                        let mut ccount = 0u32;
                        if unsafe { coop_fn(pdev, &mut ccount, ptr::null_mut()) } == VK_SUCCESS
                            && ccount > 0
                        {
                            let mut cprops: Vec<VkCoopMatrixPropsKHR> = (0..ccount)
                                .map(|_| VkCoopMatrixPropsKHR {
                                    s_type:
                                        VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_COOPERATIVE_MATRIX_PROPERTIES_KHR,
                                    p_next: ptr::null_mut(),
                                    m_size: 0,
                                    n_size: 0,
                                    k_size: 0,
                                    a_type: 0,
                                    b_type: 0,
                                    c_type: 0,
                                    result_type: 0,
                                    saturating_accumulation: 0,
                                    scope: 0,
                                })
                                .collect();
                            if unsafe { coop_fn(pdev, &mut ccount, cprops.as_mut_ptr()) }
                                == VK_SUCCESS
                            {
                                coop_ok = cprops.iter().any(|p| {
                                    p.m_size == 16
                                        && p.n_size == 16
                                        && p.k_size == 16
                                        && p.a_type == VK_COMPONENT_TYPE_FLOAT16_KHR
                                        && p.b_type == VK_COMPONENT_TYPE_FLOAT16_KHR
                                        && p.c_type == VK_COMPONENT_TYPE_FLOAT32_KHR
                                        && p.result_type == VK_COMPONENT_TYPE_FLOAT32_KHR
                                        && p.scope == VK_SCOPE_SUBGROUP_KHR
                                });
                            }
                        }
                    }
                }
            }
            if coop_ok {
                score += 500;
            }
            if best.as_ref().is_none_or(|b| score > b.score) {
                let props = &props2.properties;
                if props.api_version < vk_make_version(1, 1, 0) {
                    continue;
                }
                // Decouple subgroup arithmetic from CoopMat so tiled Wave32 GPUs
                // (and TEXTFLOW_GPU_FORCE_TILED=1) also benefit from subgroup reductions
                // and tiled FlashAttention — but only when the device actually supports
                // subgroupSizeControl.
                let mut sg_ssc_ok = coop_ok;
                if !sg_ssc_ok
                    && has_wave32
                    && has_sg_arith
                    && props2.properties.api_version >= vk_make_version(1, 3, 0)
                {
                    let mut f_ssc = VkSubgroupSizeControlFeatures {
                        s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_SIZE_CONTROL_FEATURES,
                        p_next: ptr::null_mut(),
                        subgroup_size_control: 0,
                        compute_full_subgroups: 0,
                    };
                    let mut feats2 = VkPhysicalDeviceFeatures2 {
                        s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2,
                        p_next: (&raw mut f_ssc).cast(),
                        features: [0; 55],
                    };
                    unsafe { get_feats2(pdev, &mut feats2) };
                    sg_ssc_ok = f_ssc.subgroup_size_control != 0;
                    if sg_ssc_ok {
                        compute_full_subgroups = f_ssc.compute_full_subgroups != 0;
                    }
                }
                let subgroup_arith = sg_ssc_ok
                    && has_wave32
                    && has_sg_arith
                    && props2.properties.api_version >= vk_make_version(1, 3, 0);
                let cache_profile = format!(
                    "{:04x}-{:04x}-{:08x}-{}",
                    props.vendor_id,
                    props.device_id,
                    props.driver_version,
                    u8::from(subgroup_arith)
                );
                best = Some(Candidate {
                    score,
                    device: pdev,
                    queue: qfi as u32,
                    coop_mat: coop_ok,
                    subgroup_arith,
                    compute_full_subgroups,
                    max_storage_buffer_range,
                    max_compute_shared_memory_size,
                    device_local_bytes,
                    device_name: name,
                    cache_profile,
                    vendor_id: props.vendor_id,
                    device_id: props.device_id,
                    pipeline_cache_uuid: props.pipeline_cache_uuid,
                });
            }
        }

        let Some(Candidate {
            device: pdev,
            queue: qfi,
            coop_mat,
            subgroup_arith,
            compute_full_subgroups,
            max_storage_buffer_range,
            max_compute_shared_memory_size: _,
            device_local_bytes,
            device_name,
            cache_profile,
            vendor_id,
            device_id,
            pipeline_cache_uuid,
            ..
        }) = best
        else {
            unsafe { destroy_instance(instance, ptr::null()) };
            bail!("未找到支持计算队列的 Vulkan GPU 设备");
        };

        let mut mem_props: VkPhysicalDeviceMemoryProperties = unsafe { std::mem::zeroed() };
        unsafe { get_mem_props(pdev, &mut mem_props) };

        let prio = 1.0f32;
        let qci = VkDeviceQueueCreateInfo {
            s_type: VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            queue_family_index: qfi,
            queue_count: 1,
            p_queue_priorities: &prio,
        };
        let coop_ext = CString::new("VK_KHR_cooperative_matrix")?;
        let ext_ptrs = [coop_ext.as_ptr()];
        let mut f_ssc = VkSubgroupSizeControlFeatures {
            s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_SIZE_CONTROL_FEATURES,
            p_next: ptr::null_mut(),
            subgroup_size_control: 1,
            compute_full_subgroups: u32::from(compute_full_subgroups),
        };
        let mut f_vmm = VkVulkanMemoryModelFeatures {
            s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_MEMORY_MODEL_FEATURES,
            p_next: (&raw mut f_ssc).cast(),
            vulkan_memory_model: 1,
            vulkan_memory_model_device_scope: 1,
            vulkan_memory_model_availability_visibility_chains: 0,
        };
        let mut f_f16 = VkFloat16Int8Features {
            s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_FLOAT16_INT8_FEATURES,
            p_next: (&raw mut f_vmm).cast(),
            shader_float16: 1,
            shader_int8: 0,
        };
        let mut f_16b = Vk16BitStorageFeatures {
            s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_16BIT_STORAGE_FEATURES,
            p_next: (&raw mut f_f16).cast(),
            storage_buffer_16bit_access: 1,
            uniform_and_storage_buffer_16bit_access: 1,
            storage_push_constant_16: 0,
            storage_input_output_16: 0,
        };
        let f_coop = VkCoopMatrixFeaturesKHR {
            s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_COOPERATIVE_MATRIX_FEATURES_KHR,
            p_next: (&raw mut f_16b).cast(),
            cooperative_matrix: 1,
            cooperative_matrix_robust_buffer_access: 0,
        };
        let mut f_ssc_only = VkSubgroupSizeControlFeatures {
            s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_SIZE_CONTROL_FEATURES,
            p_next: ptr::null_mut(),
            subgroup_size_control: 1,
            compute_full_subgroups: u32::from(compute_full_subgroups),
        };
        let dci = VkDeviceCreateInfo {
            s_type: VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
            p_next: if coop_mat {
                (&raw const f_coop).cast()
            } else if subgroup_arith {
                (&raw mut f_ssc_only).cast()
            } else {
                ptr::null()
            },
            flags: 0,
            queue_create_info_count: 1,
            p_queue_create_infos: &qci,
            enabled_layer_count: 0,
            pp_enabled_layer_names: ptr::null(),
            enabled_extension_count: u32::from(coop_mat),
            pp_enabled_extension_names: if coop_mat {
                ext_ptrs.as_ptr()
            } else {
                ptr::null()
            },
            p_enabled_features: ptr::null(),
        };
        let mut device: *mut c_void = ptr::null_mut();
        let rc = unsafe { create_device(pdev, &dci, ptr::null(), &mut device) };
        if rc != VK_SUCCESS {
            unsafe { destroy_instance(instance, ptr::null()) };
            bail!("创建 Vulkan 设备失败 ({rc})");
        }
        let fns = match unsafe { DevFns::load(get_dpa, device) } {
            Ok(fns) => fns,
            Err(err) => {
                unsafe { destroy_instance(instance, ptr::null()) };
                return Err(err);
            }
        };
        let mut queue: *mut c_void = ptr::null_mut();
        unsafe { (fns.get_device_queue)(device, qfi, 0, &mut queue) };

        let pipe_cache = 0u64;
        let mut dsl = 0u64;
        let mut pipe_layout = 0u64;
        let mut desc_pool = 0u64;
        let mut desc_sets = [0u64; 2];
        let mut cmd_pool = 0u64;
        let mut cmd_bufs: [*mut c_void; 2] = [ptr::null_mut(); 2];
        let mut cmd_copy: [*mut c_void; 2] = [ptr::null_mut(); 2];
        let mut fences = [0u64; 2];

        let mut init_handles = || -> Result<()> {
            let bindings: [VkDescriptorSetLayoutBinding; NUM_BINDINGS] =
                std::array::from_fn(|i| VkDescriptorSetLayoutBinding {
                    binding: i as u32,
                    descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                    descriptor_count: 1,
                    stage_flags: VK_SHADER_STAGE_COMPUTE_BIT,
                    p_immutable_samplers: ptr::null(),
                });
            let dslci = VkDescriptorSetLayoutCreateInfo {
                s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                binding_count: NUM_BINDINGS as u32,
                p_bindings: bindings.as_ptr(),
            };
            ensure!(
                unsafe { (fns.create_dsl)(device, &dslci, ptr::null(), &mut dsl) } == VK_SUCCESS,
                "创建 Vulkan DescriptorSetLayout 失败"
            );

            let pcr = VkPushConstantRange {
                stage_flags: VK_SHADER_STAGE_COMPUTE_BIT,
                offset: 0,
                size: PUSH_CONST_BYTES,
            };
            let plci = VkPipelineLayoutCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                set_layout_count: 1,
                p_set_layouts: &dsl,
                push_constant_range_count: 1,
                p_push_constant_ranges: &pcr,
            };
            ensure!(
                unsafe { (fns.create_pipe_layout)(device, &plci, ptr::null(), &mut pipe_layout) }
                    == VK_SUCCESS,
                "创建 Vulkan PipelineLayout 失败"
            );

            let dps = VkDescriptorPoolSize {
                typ: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                descriptor_count: (NUM_BINDINGS * 2) as u32,
            };
            let dpci = VkDescriptorPoolCreateInfo {
                s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                max_sets: 2,
                pool_size_count: 1,
                p_pool_sizes: &dps,
            };
            ensure!(
                unsafe { (fns.create_desc_pool)(device, &dpci, ptr::null(), &mut desc_pool) }
                    == VK_SUCCESS,
                "创建 Vulkan DescriptorPool 失败"
            );

            let dsls = [dsl, dsl];
            let dsai = VkDescriptorSetAllocateInfo {
                s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
                p_next: ptr::null(),
                descriptor_pool: desc_pool,
                descriptor_set_count: 2,
                p_set_layouts: dsls.as_ptr(),
            };
            ensure!(
                unsafe { (fns.alloc_desc_sets)(device, &dsai, desc_sets.as_mut_ptr()) }
                    == VK_SUCCESS,
                "分配 Vulkan DescriptorSet 失败"
            );

            let cpci = VkCommandPoolCreateInfo {
                s_type: VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
                p_next: ptr::null(),
                flags: 2, // RESET_COMMAND_BUFFER_BIT
                queue_family_index: qfi,
            };
            ensure!(
                unsafe { (fns.create_cmd_pool)(device, &cpci, ptr::null(), &mut cmd_pool) }
                    == VK_SUCCESS,
                "创建 Vulkan CommandPool 失败"
            );

            let mut all_cmds: [*mut c_void; 4] = [ptr::null_mut(); 4];
            let cbai = VkCommandBufferAllocateInfo {
                s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
                p_next: ptr::null(),
                command_pool: cmd_pool,
                level: 0,
                command_buffer_count: 4,
            };
            ensure!(
                unsafe { (fns.alloc_cmd_bufs)(device, &cbai, all_cmds.as_mut_ptr()) } == VK_SUCCESS,
                "分配 Vulkan CommandBuffer 失败"
            );
            cmd_bufs = [all_cmds[0], all_cmds[1]];
            cmd_copy = [all_cmds[2], all_cmds[3]];

            let fci = VkFenceCreateInfo {
                s_type: VK_STRUCTURE_TYPE_FENCE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
            };
            for fence in &mut fences {
                ensure!(
                    unsafe { (fns.create_fence)(device, &fci, ptr::null(), fence) } == VK_SUCCESS,
                    "创建 Vulkan Fence 失败"
                );
            }
            Ok(())
        };

        let init_result = init_handles();
        #[allow(clippy::arc_with_non_send_sync)]
        let inner = Arc::new(ContextInner {
            _lib: lib,
            instance,
            destroy_instance,
            device,
            queue,
            drain_error: AtomicI32::new(VK_SUCCESS),
            fns,
            mem_props,
            pipe_cache,
            dsl,
            pipe_layout,
            desc_pool,
            desc_sets,
            cmd_pool,
            cmd_bufs,
            cmd_copy,
            fences,
            coop_mat,
            subgroup_arith,
            max_storage_buffer_range,
            device_local_bytes,
            device_name,
            cache_profile,
            vendor_id,
            device_id,
            pipeline_cache_uuid,
        });
        if let Err(err) = init_result {
            drop(inner);
            return Err(err);
        }
        Ok(Self { inner })
    }

    pub(crate) fn coop_mat(&self) -> bool {
        self.inner.coop_mat
    }

    pub(crate) fn subgroup_arith(&self) -> bool {
        self.inner.subgroup_arith
    }

    pub(crate) fn max_storage_buffer_range(&self) -> u64 {
        self.inner.max_storage_buffer_range
    }

    pub(crate) fn device_local_bytes(&self) -> u64 {
        self.inner.device_local_bytes
    }

    pub(crate) fn cache_profile(&self) -> &str {
        &self.inner.cache_profile
    }

    pub(crate) fn vendor_id(&self) -> u32 {
        self.inner.vendor_id
    }

    pub(crate) fn device_id(&self) -> u32 {
        self.inner.device_id
    }

    pub(crate) fn pipeline_cache_uuid(&self) -> [u8; 16] {
        self.inner.pipeline_cache_uuid
    }

    pub(crate) fn device_name(&self) -> &str {
        &self.inner.device_name
    }

    fn alloc_buffer(
        &self,
        size: u64,
        usage: u32,
        required: u32,
        preferred: u32,
        avoid: u32,
        map: bool,
    ) -> Result<Buffer> {
        let size = size.max(64).next_multiple_of(16);
        let bci = VkBufferCreateInfo {
            s_type: VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            size,
            usage,
            sharing_mode: 0,
            queue_family_index_count: 0,
            p_queue_family_indices: ptr::null(),
        };
        let mut handle = 0u64;
        let rc = unsafe {
            (self.inner.fns.create_buffer)(self.inner.device, &bci, ptr::null(), &mut handle)
        };
        ensure!(rc == VK_SUCCESS, "vkCreateBuffer 失败 ({rc})");
        let mut req = VkMemoryRequirements {
            size: 0,
            alignment: 0,
            memory_type_bits: 0,
        };
        unsafe {
            (self.inner.fns.get_buf_mem_req)(self.inner.device, handle, &mut req);
        }
        let Some(mem_idx) = find_mem_type(
            &self.inner.mem_props,
            req.memory_type_bits,
            required,
            preferred,
            avoid,
        ) else {
            unsafe { (self.inner.fns.destroy_buffer)(self.inner.device, handle, ptr::null()) };
            bail!("未找到匹配的 Vulkan 显存/内存类型");
        };
        let mai = VkMemoryAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
            p_next: ptr::null(),
            allocation_size: req.size,
            memory_type_index: mem_idx,
        };
        let mut mem = 0u64;
        let rc =
            unsafe { (self.inner.fns.alloc_mem)(self.inner.device, &mai, ptr::null(), &mut mem) };
        if rc != VK_SUCCESS {
            unsafe { (self.inner.fns.destroy_buffer)(self.inner.device, handle, ptr::null()) };
            bail!("Vulkan 显存分配失败 ({rc}, size={size})");
        }
        let rc = unsafe { (self.inner.fns.bind_buf_mem)(self.inner.device, handle, mem, 0) };
        if rc != VK_SUCCESS {
            unsafe {
                (self.inner.fns.destroy_buffer)(self.inner.device, handle, ptr::null());
                (self.inner.fns.free_mem)(self.inner.device, mem, ptr::null());
            }
            bail!("vkBindBufferMemory 失败 ({rc})");
        }
        let mut mapped = ptr::null_mut();
        if map {
            let mut raw = ptr::null_mut();
            let rc =
                unsafe { (self.inner.fns.map_mem)(self.inner.device, mem, 0, size, 0, &mut raw) };
            if rc != VK_SUCCESS {
                unsafe {
                    (self.inner.fns.destroy_buffer)(self.inner.device, handle, ptr::null());
                    (self.inner.fns.free_mem)(self.inner.device, mem, ptr::null());
                }
                bail!("vkMapMemory 失败 ({rc})");
            }
            mapped = raw.cast();
        }
        Ok(Buffer {
            handle,
            mem,
            size,
            mapped,
            ctx: self.inner.clone(),
        })
    }

    pub(crate) fn alloc_device_buffer(&self, size: u64, usage: u32) -> Result<Buffer> {
        self.alloc_buffer(
            size,
            usage,
            VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
            0,
            VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT,
            false,
        )
    }

    /// Allocate a host-mapped `DEVICE_LOCAL` buffer when the GPU exposes a large
    /// ReBAR heap (>= 1 GiB); returns `Ok(None)` if unavailable or allocation
    /// fails so the caller falls back to staged async upload.
    pub(crate) fn try_alloc_rebar_buffer(&self, size: u64, usage: u32) -> Option<Buffer> {
        let count = self.inner.mem_props.memory_type_count.min(32) as usize;
        let has_large_rebar = self.inner.mem_props.memory_types[..count].iter().any(|mt| {
            let req = VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT
                | VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT
                | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
            (mt.property_flags & req) == req
                && self.inner.mem_props.memory_heaps[mt.heap_index as usize].size >= (1 << 30)
        });
        if !has_large_rebar {
            return None;
        }
        self.alloc_buffer(
            size,
            usage,
            VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT
                | VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT
                | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
            0,
            0,
            true,
        )
        .ok()
    }

    /// Allocate a system-memory staging buffer (`avoid DEVICE_LOCAL`) so DMA
    /// uploads get full CPU write bandwidth and never consume BAR space.
    pub(crate) fn alloc_host_staging_buffer(&self, size: u64, usage: u32) -> Result<Buffer> {
        self.alloc_buffer(
            size,
            usage,
            VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
            0,
            VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
            true,
        )
    }

    /// Allocate small per-slot `Meta_u32` (used by `vkCmdDispatchIndirect` and
    /// shader headers). Prefer a large ReBAR heap (>= 1 GiB) when present so
    /// indirect dispatches read local GDDR6 instead of stalling over PCIe GTT.
    pub(crate) fn alloc_host_meta_buffer(&self, size: u64, usage: u32) -> Result<Buffer> {
        if let Some(buf) = self.try_alloc_rebar_buffer(size, usage) {
            return Ok(buf);
        }
        self.alloc_host_staging_buffer(size, usage)
    }

    pub(super) fn submit_upload_slot(&self, slot: usize) -> Result<Submission<'_, Self>> {
        let cmd = self.inner.cmd_bufs[slot];
        let fence = self.inner.fences[slot];
        let rc = unsafe { (self.inner.fns.end_cmd_buf)(cmd) };
        ensure!(rc == VK_SUCCESS, "vkEndCommandBuffer 失败 ({rc})");
        let rc = unsafe { (self.inner.fns.reset_fences)(self.inner.device, 1, &fence) };
        ensure!(rc == VK_SUCCESS, "vkResetFences 失败 ({rc})");
        let si = VkSubmitInfo {
            s_type: VK_STRUCTURE_TYPE_SUBMIT_INFO,
            p_next: ptr::null(),
            wait_semaphore_count: 0,
            p_wait_semaphores: ptr::null(),
            p_wait_dst_stage_mask: ptr::null(),
            command_buffer_count: 1,
            p_command_buffers: &cmd,
            signal_semaphore_count: 0,
            p_signal_semaphores: ptr::null(),
        };
        let guard = Submission::armed(self);
        let rc = unsafe { (self.inner.fns.queue_submit)(self.inner.queue, 1, &si, fence) };
        ensure!(rc == VK_SUCCESS, "vkQueueSubmit 失败 ({rc})");
        Ok(guard)
    }

    pub(super) fn copy_buffer_async_slot(
        &self,
        slot: usize,
        src: &Buffer,
        src_off: u64,
        dst: &Buffer,
        dst_off: u64,
        size: u64,
    ) -> Result<Submission<'_, Self>> {
        self.begin_slot(slot)?;
        self.copy_buffer_slot(slot, src, src_off, dst, dst_off, size);
        self.submit_upload_slot(slot)
    }

    pub(crate) fn alloc_host_readback_buffer(&self, size: u64, usage: u32) -> Result<Buffer> {
        self.alloc_buffer(
            size,
            usage,
            VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
            VK_MEMORY_PROPERTY_HOST_CACHED_BIT,
            0,
            true,
        )
    }

    pub(crate) fn upload_to_device(
        &self,
        src: &[u8],
        dst: &Buffer,
        dst_offset: u64,
        staging: &mut Buffer,
    ) -> Result<()> {
        let cap = staging.size as usize;
        let mut off = 0usize;
        while off < src.len() {
            let chunk = (src.len() - off).min(cap);
            staging.mapped_slice_mut()[..chunk].copy_from_slice(&src[off..off + chunk]);
            self.begin()?;
            let copy = VkBufferCopy {
                src_offset: 0,
                dst_offset: dst_offset + off as u64,
                size: chunk as u64,
            };
            unsafe {
                (self.inner.fns.cmd_copy_buf)(
                    self.inner.cmd_bufs[0],
                    staging.handle,
                    dst.handle,
                    1,
                    &copy,
                );
            }
            self.submit_and_wait()?;
            off += chunk;
        }
        Ok(())
    }

    pub(crate) fn create_pipelines_batch(
        &self,
        specs: &[(&[u32], Option<u32>)],
        initial_cache: &[u8],
    ) -> Result<(Vec<Pipeline>, Option<Vec<u8>>)> {
        let valid_cache = initial_cache.len() >= 32
            && u32::from_le_bytes(initial_cache[0..4].try_into().unwrap()) >= 32
            && u32::from_le_bytes(initial_cache[4..8].try_into().unwrap()) == 1
            && u32::from_le_bytes(initial_cache[8..12].try_into().unwrap()) == self.inner.vendor_id
            && u32::from_le_bytes(initial_cache[12..16].try_into().unwrap())
                == self.inner.device_id
            && initial_cache[16..32] == self.inner.pipeline_cache_uuid;
        let pcci = VkPipelineCacheCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_CACHE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            initial_data_size: if valid_cache { initial_cache.len() } else { 0 },
            p_initial_data: if valid_cache {
                initial_cache.as_ptr().cast()
            } else {
                ptr::null()
            },
        };
        let mut cache = 0u64;
        let rc = unsafe {
            (self.inner.fns.create_pipe_cache)(self.inner.device, &pcci, ptr::null(), &mut cache)
        };
        ensure!(rc == VK_SUCCESS, "创建 Vulkan PipelineCache 失败 ({rc})");

        let mut modules = Vec::with_capacity(specs.len());
        let req_subs: Vec<Option<VkRequiredSubgroupSizeCreateInfo>> = specs
            .iter()
            .map(|(_, req)| {
                req.map(|s| VkRequiredSubgroupSizeCreateInfo {
                    s_type:
                        VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_REQUIRED_SUBGROUP_SIZE_CREATE_INFO,
                    p_next: ptr::null(),
                    required_subgroup_size: s,
                })
            })
            .collect();
        for (spirv, _) in specs {
            let smci = VkShaderModuleCreateInfo {
                s_type: VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                code_size: std::mem::size_of_val(*spirv),
                p_code: spirv.as_ptr(),
            };
            let mut module = 0u64;
            let rc = unsafe {
                (self.inner.fns.create_shader)(self.inner.device, &smci, ptr::null(), &mut module)
            };
            if rc != VK_SUCCESS {
                for m in modules {
                    unsafe { (self.inner.fns.destroy_shader)(self.inner.device, m, ptr::null()) };
                }
                unsafe {
                    (self.inner.fns.destroy_pipe_cache)(self.inner.device, cache, ptr::null())
                };
                bail!("vkCreateShaderModule 失败 ({rc})");
            }
            modules.push(module);
        }

        let cpcis: Vec<VkComputePipelineCreateInfo> = modules
            .iter()
            .zip(&req_subs)
            .map(|(&module, req)| VkComputePipelineCreateInfo {
                s_type: VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                stage: VkPipelineShaderStageCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                    p_next: req.as_ref().map_or(ptr::null(), |r| (&raw const *r).cast()),
                    flags: 0,
                    stage: VK_SHADER_STAGE_COMPUTE_BIT,
                    module,
                    p_name: c"main".as_ptr(),
                    p_specialization_info: ptr::null(),
                },
                layout: self.inner.pipe_layout,
                base_pipeline_handle: 0,
                base_pipeline_index: -1,
            })
            .collect();
        let mut handles = vec![0u64; specs.len()];
        let rc = unsafe {
            (self.inner.fns.create_compute_pipes)(
                self.inner.device,
                cache,
                cpcis.len() as u32,
                cpcis.as_ptr(),
                ptr::null(),
                handles.as_mut_ptr(),
            )
        };
        for m in modules {
            unsafe { (self.inner.fns.destroy_shader)(self.inner.device, m, ptr::null()) };
        }
        if rc != VK_SUCCESS {
            for h in handles {
                if h != 0 {
                    unsafe { (self.inner.fns.destroy_pipe)(self.inner.device, h, ptr::null()) };
                }
            }
            unsafe { (self.inner.fns.destroy_pipe_cache)(self.inner.device, cache, ptr::null()) };
            bail!("vkCreateComputePipelines 失败 ({rc})");
        }

        let mut exported = None;
        let mut size = 0usize;
        let rc = unsafe {
            (self.inner.fns.get_pipe_cache_data)(
                self.inner.device,
                cache,
                &mut size,
                ptr::null_mut(),
            )
        };
        if rc == VK_SUCCESS && size >= 32 {
            let mut data = vec![0u8; size];
            let rc2 = unsafe {
                (self.inner.fns.get_pipe_cache_data)(
                    self.inner.device,
                    cache,
                    &mut size,
                    data.as_mut_ptr().cast(),
                )
            };
            if rc2 == VK_SUCCESS {
                data.truncate(size);
                if !valid_cache || data != initial_cache {
                    exported = Some(data);
                }
            }
        }
        unsafe { (self.inner.fns.destroy_pipe_cache)(self.inner.device, cache, ptr::null()) };
        let pipes = handles
            .into_iter()
            .map(|handle| Pipeline {
                handle,
                ctx: self.inner.clone(),
            })
            .collect();
        Ok((pipes, exported))
    }

    pub(super) fn create_pipeline(
        &self,
        spirv: &[u32],
        req_subgroup_size: Option<u32>,
    ) -> Result<Pipeline> {
        let (mut pipes, _) = self.create_pipelines_batch(&[(spirv, req_subgroup_size)], &[])?;
        Ok(pipes.pop().unwrap())
    }

    pub(crate) fn update_bindings_slot(&self, slot: usize, buffers: [&Buffer; NUM_BINDINGS]) {
        let infos: [VkDescriptorBufferInfo; NUM_BINDINGS] =
            std::array::from_fn(|i| VkDescriptorBufferInfo {
                buffer: buffers[i].handle,
                offset: 0,
                range: VK_WHOLE_SIZE,
            });
        let writes: [VkWriteDescriptorSet; NUM_BINDINGS] =
            std::array::from_fn(|i| VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: ptr::null(),
                dst_set: self.inner.desc_sets[slot],
                dst_binding: i as u32,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                p_image_info: ptr::null(),
                p_buffer_info: &infos[i],
                p_texel_buffer_view: ptr::null(),
            });
        unsafe {
            (self.inner.fns.update_desc_sets)(
                self.inner.device,
                NUM_BINDINGS as u32,
                writes.as_ptr(),
                0,
                ptr::null(),
            );
        }
    }

    pub(super) fn begin_slot_flags(&self, slot: usize, one_time: bool) -> Result<()> {
        let cmd = self.inner.cmd_bufs[slot];
        let rc = unsafe { (self.inner.fns.reset_cmd_buf)(cmd, 0) };
        ensure!(rc == VK_SUCCESS, "vkResetCommandBuffer 失败 ({rc})");
        let bi = VkCommandBufferBeginInfo {
            s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
            p_next: ptr::null(),
            flags: u32::from(one_time),
            p_inheritance_info: ptr::null(),
        };
        let rc = unsafe { (self.inner.fns.begin_cmd_buf)(cmd, &bi) };
        ensure!(rc == VK_SUCCESS, "vkBeginCommandBuffer 失败 ({rc})");
        Ok(())
    }

    pub(crate) fn begin_slot(&self, slot: usize) -> Result<()> {
        self.begin_slot_flags(slot, true)
    }

    pub(super) fn begin(&self) -> Result<()> {
        self.begin_slot_flags(0, true)
    }

    pub(crate) fn end_slot(&self, slot: usize) -> Result<()> {
        let rc = unsafe { (self.inner.fns.end_cmd_buf)(self.inner.cmd_bufs[slot]) };
        ensure!(rc == VK_SUCCESS, "vkEndCommandBuffer 失败 ({rc})");
        Ok(())
    }

    pub(super) fn record_copy_slot(
        &self,
        slot: usize,
        src: &Buffer,
        dst: &Buffer,
        size: u64,
    ) -> Result<()> {
        let cmd = self.inner.cmd_copy[slot];
        let rc = unsafe { (self.inner.fns.reset_cmd_buf)(cmd, 0) };
        ensure!(rc == VK_SUCCESS, "vkResetCommandBuffer 失败 ({rc})");
        let bi = VkCommandBufferBeginInfo {
            s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
            p_next: ptr::null(),
            flags: 0,
            p_inheritance_info: ptr::null(),
        };
        let rc = unsafe { (self.inner.fns.begin_cmd_buf)(cmd, &bi) };
        ensure!(rc == VK_SUCCESS, "vkBeginCommandBuffer 失败 ({rc})");
        let copy = VkBufferCopy {
            src_offset: 0,
            dst_offset: 0,
            size,
        };
        unsafe {
            (self.inner.fns.cmd_copy_buf)(cmd, src.handle, dst.handle, 1, &copy);
        }
        let rc = unsafe { (self.inner.fns.end_cmd_buf)(cmd) };
        ensure!(rc == VK_SUCCESS, "vkEndCommandBuffer 失败 ({rc})");
        Ok(())
    }

    pub(super) fn inter_wave_barrier_slot(&self, slot: usize) {
        let b = VkMemoryBarrier {
            s_type: VK_STRUCTURE_TYPE_MEMORY_BARRIER,
            p_next: ptr::null(),
            src_access_mask: VK_ACCESS_SHADER_WRITE_BIT,
            dst_access_mask: VK_ACCESS_SHADER_READ_BIT
                | VK_ACCESS_SHADER_WRITE_BIT
                | VK_ACCESS_INDIRECT_COMMAND_READ_BIT,
        };
        unsafe {
            (self.inner.fns.cmd_barrier)(
                self.inner.cmd_bufs[slot],
                VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_TRANSFER_BIT,
                VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_DRAW_INDIRECT_BIT,
                0,
                1,
                &b,
                0,
                ptr::null(),
                0,
                ptr::null(),
            );
        }
    }

    pub(super) fn dispatch_indirect_slot(
        &self,
        slot: usize,
        pipe: &Pipeline,
        push: &[u32],
        indirect_buf: &Buffer,
        indirect_byte_offset: u64,
    ) {
        debug_assert!(std::mem::size_of_val(push) <= PUSH_CONST_BYTES as usize);
        let cmd = self.inner.cmd_bufs[slot];
        unsafe {
            (self.inner.fns.cmd_bind_pipe)(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, pipe.handle);
            (self.inner.fns.cmd_push_const)(
                cmd,
                self.inner.pipe_layout,
                VK_SHADER_STAGE_COMPUTE_BIT,
                0,
                std::mem::size_of_val(push) as u32,
                push.as_ptr().cast(),
            );
            (self.inner.fns.cmd_dispatch_indirect)(cmd, indirect_buf.handle, indirect_byte_offset);
        }
    }

    pub(super) fn submit_two_slot(&self, slot: usize) -> Result<()> {
        let cmds = [self.inner.cmd_bufs[slot], self.inner.cmd_copy[slot]];
        let fence = self.inner.fences[slot];
        let rc = unsafe { (self.inner.fns.reset_fences)(self.inner.device, 1, &fence) };
        ensure!(rc == VK_SUCCESS, "vkResetFences 失败 ({rc})");
        let si = VkSubmitInfo {
            s_type: VK_STRUCTURE_TYPE_SUBMIT_INFO,
            p_next: ptr::null(),
            wait_semaphore_count: 0,
            p_wait_semaphores: ptr::null(),
            p_wait_dst_stage_mask: ptr::null(),
            command_buffer_count: 2,
            p_command_buffers: cmds.as_ptr(),
            signal_semaphore_count: 0,
            p_signal_semaphores: ptr::null(),
        };
        let rc = unsafe { (self.inner.fns.queue_submit)(self.inner.queue, 1, &si, fence) };
        ensure!(rc == VK_SUCCESS, "vkQueueSubmit 失败 ({rc})");
        Ok(())
    }

    pub(crate) fn bind_descriptors_slot(&self, slot: usize) {
        unsafe {
            (self.inner.fns.cmd_bind_desc_sets)(
                self.inner.cmd_bufs[slot],
                VK_PIPELINE_BIND_POINT_COMPUTE,
                self.inner.pipe_layout,
                0,
                1,
                &self.inner.desc_sets[slot],
                0,
                ptr::null(),
            );
        }
    }

    pub(crate) fn dispatch_slot(
        &self,
        slot: usize,
        pipe: &Pipeline,
        push: &[u32],
        gx: u32,
        gy: u32,
        gz: u32,
    ) {
        debug_assert!(std::mem::size_of_val(push) <= PUSH_CONST_BYTES as usize);
        let cmd = self.inner.cmd_bufs[slot];
        unsafe {
            (self.inner.fns.cmd_bind_pipe)(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, pipe.handle);
            (self.inner.fns.cmd_push_const)(
                cmd,
                self.inner.pipe_layout,
                VK_SHADER_STAGE_COMPUTE_BIT,
                0,
                std::mem::size_of_val(push) as u32,
                push.as_ptr().cast(),
            );
            (self.inner.fns.cmd_dispatch)(cmd, gx, gy, gz);
        }
    }

    pub(crate) fn compute_barrier_slot(&self, slot: usize) {
        let b = VkMemoryBarrier {
            s_type: VK_STRUCTURE_TYPE_MEMORY_BARRIER,
            p_next: ptr::null(),
            src_access_mask: VK_ACCESS_SHADER_WRITE_BIT,
            dst_access_mask: VK_ACCESS_SHADER_READ_BIT | VK_ACCESS_SHADER_WRITE_BIT,
        };
        unsafe {
            (self.inner.fns.cmd_barrier)(
                self.inner.cmd_bufs[slot],
                VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                0,
                1,
                &b,
                0,
                ptr::null(),
                0,
                ptr::null(),
            );
        }
    }

    pub(crate) fn transfer_read_barrier_slot(&self, slot: usize) {
        let b = VkMemoryBarrier {
            s_type: VK_STRUCTURE_TYPE_MEMORY_BARRIER,
            p_next: ptr::null(),
            src_access_mask: VK_ACCESS_SHADER_WRITE_BIT,
            dst_access_mask: VK_ACCESS_TRANSFER_READ_BIT,
        };
        unsafe {
            (self.inner.fns.cmd_barrier)(
                self.inner.cmd_bufs[slot],
                VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                VK_PIPELINE_STAGE_TRANSFER_BIT,
                0,
                1,
                &b,
                0,
                ptr::null(),
                0,
                ptr::null(),
            );
        }
    }

    pub(crate) fn transfer_to_compute_barrier_slot(&self, slot: usize) {
        let b = VkMemoryBarrier {
            s_type: VK_STRUCTURE_TYPE_MEMORY_BARRIER,
            p_next: ptr::null(),
            src_access_mask: VK_ACCESS_TRANSFER_WRITE_BIT,
            dst_access_mask: VK_ACCESS_SHADER_READ_BIT | VK_ACCESS_SHADER_WRITE_BIT,
        };
        unsafe {
            (self.inner.fns.cmd_barrier)(
                self.inner.cmd_bufs[slot],
                VK_PIPELINE_STAGE_TRANSFER_BIT,
                VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                0,
                1,
                &b,
                0,
                ptr::null(),
                0,
                ptr::null(),
            );
        }
    }

    pub(crate) fn copy_buffer_slot(
        &self,
        slot: usize,
        src: &Buffer,
        src_off: u64,
        dst: &Buffer,
        dst_off: u64,
        size: u64,
    ) {
        let copy = VkBufferCopy {
            src_offset: src_off,
            dst_offset: dst_off,
            size,
        };
        unsafe {
            (self.inner.fns.cmd_copy_buf)(
                self.inner.cmd_bufs[slot],
                src.handle,
                dst.handle,
                1,
                &copy,
            );
        }
    }

    pub(super) fn copy_buffer(
        &self,
        src: &Buffer,
        src_off: u64,
        dst: &Buffer,
        dst_off: u64,
        size: u64,
    ) {
        self.copy_buffer_slot(0, src, src_off, dst, dst_off, size);
    }

    pub(crate) fn submit_and_wait_slot(&self, slot: usize) -> Result<()> {
        self.submit_upload_slot(slot)?.wait(slot)
    }

    pub(super) fn submit_and_wait(&self) -> Result<()> {
        self.submit_and_wait_slot(0)
    }
}

impl Queue for VkContext {
    fn ensure_usable(&self) -> Result<()> {
        let rc = self.inner.drain_error.load(Ordering::Relaxed);
        ensure!(
            rc == VK_SUCCESS,
            "Vulkan 队列未能排空 ({rc})，请重新启动推理进程"
        );
        Ok(())
    }

    fn submit_slot(&self, slot: usize) -> Result<()> {
        self.submit_two_slot(slot)
    }

    fn wait_slot(&self, slot: usize) -> Result<()> {
        let fence = self.inner.fences[slot];
        let rc =
            unsafe { (self.inner.fns.wait_for_fences)(self.inner.device, 1, &fence, 1, u64::MAX) };
        ensure!(rc == VK_SUCCESS, "vkWaitForFences 失败 ({rc})");
        Ok(())
    }

    fn drain_or_disable(&self) {
        // A failed submit may have reset the fence without signalling it.
        // Wait on the queue itself, before any command or buffer is reused.
        let rc = unsafe { (self.inner.fns.queue_wait_idle)(self.inner.queue) };
        if rc != VK_SUCCESS {
            self.inner.drain_error.store(rc, Ordering::Relaxed);
        }
    }
}

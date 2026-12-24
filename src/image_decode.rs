//! Decode already-authorized bytes with ImageIO or WIC. Never hand it a file or URL.
use std::path::Path;

pub(super) const MAX_FILE_BYTES: u64 = 12 * 1024 * 1024;

#[cfg(any(target_os = "macos", windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImageKind {
    Png,
    Jpeg,
    Webp,
    Heic,
    Heif,
}

#[cfg(target_os = "macos")]
impl ImageKind {
    const fn uti(self) -> &'static std::ffi::CStr {
        match self {
            Self::Png => c"public.png",
            Self::Jpeg => c"public.jpeg",
            Self::Webp => c"org.webmproject.webp",
            Self::Heic => c"public.heic",
            Self::Heif => c"public.heif",
        }
    }
}

pub(super) fn supported_path(path: &Path) -> bool {
    path.extension().is_some_and(|ext| {
        ["png", "jpg", "jpeg", "heic", "heif", "webp"]
            .iter()
            .any(|kind| ext.eq_ignore_ascii_case(kind))
    })
}

#[cfg(any(target_os = "macos", windows, test))]
fn sniff(bytes: &[u8]) -> Option<ImageKind> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(ImageKind::Png);
    }
    if bytes.starts_with(b"\xff\xd8\xff") {
        return Some(ImageKind::Jpeg);
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return Some(ImageKind::Webp);
    }
    // HEIF's ftyp contains a major brand, minor version, and aligned compatible
    // brands. Do not scan bytes beyond this box (e.g. inside EXIF or payloads).
    if bytes.get(4..8)? != b"ftyp" {
        return None;
    }
    let (header, size) = match u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?) {
        1 => (
            16,
            usize::try_from(u64::from_be_bytes(bytes.get(8..16)?.try_into().ok()?)).ok()?,
        ),
        0 => (8, bytes.len()),
        size => (8, size as usize),
    };
    let major = bytes.get(header..header + 4)?;
    let (compatible, []) = bytes.get(header + 8..size)?.as_chunks::<4>() else {
        return None;
    };
    let mut format = None;
    for brand in std::iter::once(major).chain(compatible.iter().map(<[u8; 4]>::as_slice)) {
        match brand {
            b"heic" | b"heix" => return Some(ImageKind::Heic),
            b"mif1" => format = Some(ImageKind::Heif),
            _ => {}
        }
    }
    format
}
#[cfg(target_os = "macos")]
mod native {
    use std::{
        ffi::{CStr, c_char, c_void},
        ptr, slice,
    };

    type Ref = *const c_void;
    type Mutable = *mut c_void;
    const UTF8: u32 = 0x0800_0100;
    const CF_SINT64: isize = 4;
    // Darwin CFNumber.h: kCFNumberFloat64Type = 6
    const CF_FLOAT64: isize = 6;
    const MAX_INPUT_PIXELS: i64 = 32_000_000;
    const THUMBNAIL_SIDE: i64 = 512;
    const JPEG_QUALITY: f64 = 0.85;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanTrue: Ref;
        static kCFBooleanFalse: Ref;
        fn CFRelease(value: Ref);
        fn CFEqual(a: Ref, b: Ref) -> u8;
        fn CFGetTypeID(value: Ref) -> usize;
        fn CFNumberGetTypeID() -> usize;
        fn CFStringCreateWithCString(allocator: Ref, string: *const c_char, encoding: u32) -> Ref;
        fn CFDataCreate(allocator: Ref, bytes: *const u8, length: isize) -> Ref;
        fn CFDataCreateMutable(allocator: Ref, capacity: isize) -> Mutable;
        fn CFDataGetLength(data: Ref) -> isize;
        fn CFDataGetBytePtr(data: Ref) -> *const u8;
        fn CFNumberCreate(allocator: Ref, kind: isize, value: Ref) -> Ref;
        fn CFNumberGetValue(number: Ref, kind: isize, value: Mutable) -> u8;
        fn CFDictionaryCreate(
            allocator: Ref,
            keys: *const Ref,
            values: *const Ref,
            count: isize,
            key_callbacks: Ref,
            value_callbacks: Ref,
        ) -> Ref;
        fn CFDictionaryGetValue(dictionary: Ref, key: Ref) -> Ref;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGImageGetAlphaInfo(image: Ref) -> u32;
    }

    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        static kCGImagePropertyPixelWidth: Ref;
        static kCGImagePropertyPixelHeight: Ref;
        static kCGImagePropertyHasAlpha: Ref;
        static kCGImageSourceShouldCache: Ref;
        static kCGImageSourceCreateThumbnailFromImageAlways: Ref;
        static kCGImageSourceCreateThumbnailWithTransform: Ref;
        static kCGImageSourceThumbnailMaxPixelSize: Ref;
        static kCGImageDestinationLossyCompressionQuality: Ref;
        fn CGImageSourceCreateWithData(data: Ref, options: Ref) -> Ref;
        fn CGImageSourceGetCount(source: Ref) -> usize;
        fn CGImageSourceGetType(source: Ref) -> Ref;
        fn CGImageSourceCopyPropertiesAtIndex(source: Ref, index: usize, options: Ref) -> Ref;
        fn CGImageSourceCreateThumbnailAtIndex(source: Ref, index: usize, options: Ref) -> Ref;
        fn CGImageDestinationCreateWithData(
            data: Mutable,
            format: Ref,
            count: usize,
            options: Ref,
        ) -> Ref;
        fn CGImageDestinationAddImage(destination: Ref, image: Ref, options: Ref);
        fn CGImageDestinationFinalize(destination: Ref) -> bool;
    }

    struct Owned(Ref);

    impl Owned {
        fn new(p: Ref) -> Option<Self> {
            (!p.is_null()).then(|| Self(p))
        }

        fn string(s: &CStr) -> Option<Self> {
            Self::new(unsafe { CFStringCreateWithCString(ptr::null(), s.as_ptr(), UTF8) })
        }
    }

    impl Drop for Owned {
        fn drop(&mut self) {
            unsafe { CFRelease(self.0) }
        }
    }

    // All keys and values are framework constants or held by the caller while
    // ImageIO uses this dictionary. No callbacks or transferred ownership.
    fn options<const N: usize>(keys: [Ref; N], values: [Ref; N]) -> Option<Owned> {
        Owned::new(unsafe {
            CFDictionaryCreate(
                ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                N as isize,
                ptr::null(),
                ptr::null(),
            )
        })
    }

    fn dimension(props: Ref, key: Ref) -> Option<i64> {
        let mut value = 0_i64;
        unsafe {
            let number = CFDictionaryGetValue(props, key);
            if number.is_null()
                || CFGetTypeID(number) != CFNumberGetTypeID()
                || CFNumberGetValue(number, CF_SINT64, (&mut value as *mut i64).cast()) == 0
            {
                return None;
            }
        }
        (value > 0).then_some(value)
    }

    fn has_alpha(props: Ref) -> bool {
        unsafe {
            let flag = CFDictionaryGetValue(props, kCGImagePropertyHasAlpha);
            !flag.is_null() && CFEqual(flag, kCFBooleanTrue) != 0
        }
    }

    pub(super) fn thumbnail(bytes: &[u8]) -> Option<Vec<u8>> {
        // Reject unapproved formats before sending even metadata to an OS decoder.
        let expected_kind = super::sniff(bytes)?;
        let expected = Owned::string(expected_kind.uti())?;
        // Generic HEIF (mif1) may still contain a HEVC-coded primary image.
        let heic = (expected_kind == super::ImageKind::Heif)
            .then(|| Owned::string(c"public.heic"))
            .flatten();
        unsafe {
            let data = Owned::new(CFDataCreate(
                ptr::null(),
                bytes.as_ptr(),
                bytes.len().try_into().ok()?,
            ))?;
            let no_cache = options([kCGImageSourceShouldCache], [kCFBooleanFalse])?;
            let source = Owned::new(CGImageSourceCreateWithData(data.0, no_cache.0))?;
            let format = CGImageSourceGetType(source.0);
            if format.is_null()
                || (CFEqual(format, expected.0) == 0
                    && heic
                        .as_ref()
                        .is_none_or(|heic| CFEqual(format, heic.0) == 0))
                || CGImageSourceGetCount(source.0) != 1
            {
                return None;
            }
            let properties =
                Owned::new(CGImageSourceCopyPropertiesAtIndex(source.0, 0, no_cache.0))?;
            let width = dimension(properties.0, kCGImagePropertyPixelWidth)?;
            let height = dimension(properties.0, kCGImagePropertyPixelHeight)?;
            if width.checked_mul(height)? > MAX_INPUT_PIXELS {
                return None;
            }
            let max_side = Owned::new(CFNumberCreate(
                ptr::null(),
                CF_SINT64,
                (&THUMBNAIL_SIDE as *const i64).cast(),
            ))?;
            let thumbnail_options = options(
                [
                    kCGImageSourceShouldCache,
                    kCGImageSourceCreateThumbnailFromImageAlways,
                    kCGImageSourceCreateThumbnailWithTransform,
                    kCGImageSourceThumbnailMaxPixelSize,
                ],
                [kCFBooleanFalse, kCFBooleanTrue, kCFBooleanTrue, max_side.0],
            )?;
            let image = Owned::new(CGImageSourceCreateThumbnailAtIndex(
                source.0,
                0,
                thumbnail_options.0,
            ))?;
            // Darwin CGImage.h CGImageAlphaInfo: None (0), NoneSkipLast (5), NoneSkipFirst (6).
            // Apple's HEIF thumbnailer renders opaque HEIC/HEIF into an RGBA buffer (PremultipliedLast = 1),
            // so combine kCGImagePropertyHasAlpha with CGImageGetAlphaInfo.
            let opaque = !has_alpha(properties.0)
                && (matches!(CGImageGetAlphaInfo(image.0), 0 | 5 | 6)
                    || matches!(
                        expected_kind,
                        super::ImageKind::Heic | super::ImageKind::Heif
                    ));
            let (dest_format, _quality_number, dest_options) = if opaque {
                let number = Owned::new(CFNumberCreate(
                    ptr::null(),
                    CF_FLOAT64,
                    (&JPEG_QUALITY as *const f64).cast(),
                ))?;
                let opts = options([kCGImageDestinationLossyCompressionQuality], [number.0])?;
                (Owned::string(c"public.jpeg")?, Some(number), Some(opts))
            } else {
                (Owned::string(c"public.png")?, None, None)
            };
            let output = Owned::new(CFDataCreateMutable(ptr::null(), 0))?;
            let destination = Owned::new(CGImageDestinationCreateWithData(
                output.0.cast_mut(),
                dest_format.0,
                1,
                ptr::null(),
            ))?;
            CGImageDestinationAddImage(
                destination.0,
                image.0,
                dest_options.as_ref().map_or(ptr::null(), |opts| opts.0),
            );
            if !CGImageDestinationFinalize(destination.0) {
                return None;
            }
            let length = usize::try_from(CFDataGetLength(output.0)).ok()?;
            let start = CFDataGetBytePtr(output.0);
            if start.is_null() || length == 0 || length as u64 > crate::gemma::IMAGE_MAX_BYTES {
                return None;
            }
            Some(slice::from_raw_parts(start, length).to_vec())
        }
    }

    #[cfg(test)]
    pub(super) fn dimensions(bytes: &[u8]) -> Option<(i64, i64)> {
        unsafe {
            let data = Owned::new(CFDataCreate(
                ptr::null(),
                bytes.as_ptr(),
                bytes.len().try_into().ok()?,
            ))?;
            let no_cache = options([kCGImageSourceShouldCache], [kCFBooleanFalse])?;
            let source = Owned::new(CGImageSourceCreateWithData(data.0, no_cache.0))?;
            let properties =
                Owned::new(CGImageSourceCopyPropertiesAtIndex(source.0, 0, no_cache.0))?;
            Some((
                dimension(properties.0, kCGImagePropertyPixelWidth)?,
                dimension(properties.0, kCGImagePropertyPixelHeight)?,
            ))
        }
    }
}

#[cfg(windows)]
mod native {
    use std::ptr;
    use std::sync::Once;
    use windows::{
        Win32::{
            Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK},
            Graphics::Imaging::{
                CLSID_WICImagingFactory, GUID_ContainerFormatHeif, GUID_ContainerFormatJpeg,
                GUID_ContainerFormatPng, GUID_ContainerFormatWebp, GUID_WICPixelFormat8bppGray,
                GUID_WICPixelFormat16bppBGR555, GUID_WICPixelFormat16bppBGR565,
                GUID_WICPixelFormat16bppGray, GUID_WICPixelFormat24bppBGR,
                GUID_WICPixelFormat24bppRGB, GUID_WICPixelFormat32bppBGR,
                GUID_WICPixelFormat32bppBGR101010, GUID_WICPixelFormat32bppBGRA,
                GUID_WICPixelFormat32bppRGB, GUID_WICPixelFormatBlackWhite, IWICBitmapFrameEncode,
                IWICBitmapSource, IWICImagingFactory, IWICPalette, WICBitmapDitherTypeNone,
                WICBitmapEncoderNoCache, WICBitmapInterpolationModeFant,
                WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
            },
            System::Com::StructuredStorage::IPropertyBag2,
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoIncrementMTAUsage,
                CoInitializeEx, CoUninitialize, IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
            },
            UI::Shell::SHCreateMemStream,
        },
        core::{GUID, HRESULT, Interface},
    };

    const MAX_INPUT_PIXELS: u64 = 32_000_000;
    const THUMBNAIL_SIDE: u32 = 512;
    const JPEG_QUALITY: f32 = 0.85;

    static WIC_MTA_INIT: Once = Once::new();

    struct ComGuard(bool);

    impl ComGuard {
        fn init() -> Option<Self> {
            WIC_MTA_INIT.call_once(|| {
                let _ = unsafe { CoIncrementMTAUsage() };
            });
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if hr == S_OK || hr == S_FALSE {
                Some(Self(true))
            } else if hr == RPC_E_CHANGED_MODE {
                Some(Self(false))
            } else {
                None
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn expected_container(kind: super::ImageKind) -> GUID {
        match kind {
            super::ImageKind::Png => GUID_ContainerFormatPng,
            super::ImageKind::Jpeg => GUID_ContainerFormatJpeg,
            super::ImageKind::Webp => GUID_ContainerFormatWebp,
            super::ImageKind::Heic | super::ImageKind::Heif => GUID_ContainerFormatHeif,
        }
    }

    fn is_known_opaque_format(format: &GUID) -> bool {
        *format == GUID_WICPixelFormat24bppBGR
            || *format == GUID_WICPixelFormat24bppRGB
            || *format == GUID_WICPixelFormat32bppBGR
            || *format == GUID_WICPixelFormat32bppRGB
            || *format == GUID_WICPixelFormat32bppBGR101010
            || *format == GUID_WICPixelFormat16bppBGR555
            || *format == GUID_WICPixelFormat16bppBGR565
            || *format == GUID_WICPixelFormat8bppGray
            || *format == GUID_WICPixelFormat16bppGray
            || *format == GUID_WICPixelFormatBlackWhite
    }

    fn scaled_dimensions(width: u32, height: u32, max_side: u32) -> (u32, u32) {
        if width >= height {
            let scaled_h =
                (u64::from(height) * u64::from(max_side) + u64::from(width) / 2) / u64::from(width);
            (max_side, scaled_h.clamp(1, u64::from(max_side)) as u32)
        } else {
            let scaled_w = (u64::from(width) * u64::from(max_side) + u64::from(height) / 2)
                / u64::from(height);
            (scaled_w.clamp(1, u64::from(max_side)) as u32, max_side)
        }
    }

    fn convert_source(
        factory: &IWICImagingFactory,
        source: &IWICBitmapSource,
        format: &GUID,
    ) -> Option<IWICBitmapSource> {
        let converter = unsafe { factory.CreateFormatConverter() }.ok()?;
        unsafe {
            converter.Initialize(
                source,
                format,
                WICBitmapDitherTypeNone,
                None::<&IWICPalette>,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
        }
        .ok()?;
        converter.cast().ok()
    }

    fn source_has_alpha(
        factory: &IWICImagingFactory,
        source: &IWICBitmapSource,
        width: u32,
        height: u32,
    ) -> Option<(bool, Option<IWICBitmapSource>)> {
        let format = unsafe { source.GetPixelFormat() }.ok()?;
        if is_known_opaque_format(&format) {
            return Some((false, None));
        }
        let bgra = if format == GUID_WICPixelFormat32bppBGRA {
            source.clone()
        } else {
            convert_source(factory, source, &GUID_WICPixelFormat32bppBGRA)?
        };
        let stride = width.checked_mul(4)?;
        let len = usize::try_from(stride.checked_mul(height)?).ok()?;
        let mut pixels = vec![0_u8; len];
        unsafe { bgra.CopyPixels(ptr::null(), stride, &mut pixels) }.ok()?;
        let (chunks, []) = pixels.as_chunks::<4>() else {
            return None;
        };
        let has_alpha = chunks.iter().any(|px| px[3] != 255);
        Some((has_alpha, Some(bgra)))
    }

    fn set_jpeg_quality(bag: &IPropertyBag2, quality: f32) -> windows::core::Result<()> {
        const VT_R4: u16 = 4;
        const PROPBAG2_TYPE_DATA: u32 = 1;

        #[repr(C)]
        struct RawPropBag2 {
            dw_type: u32,
            vt: u16,
            cf_type: u16,
            dw_hint: u32,
            pstr_name: *mut u16,
            clsid: GUID,
        }

        #[repr(C)]
        union RawVariantData {
            flt_val: f32,
            _record: [*mut core::ffi::c_void; 2],
        }

        #[repr(C)]
        struct RawVariant {
            vt: u16,
            w_reserved1: u16,
            w_reserved2: u16,
            w_reserved3: u16,
            data: RawVariantData,
        }

        type WriteFn = unsafe extern "system" fn(
            this: *mut core::ffi::c_void,
            cproperties: u32,
            ppropbag: *const RawPropBag2,
            pvarvalue: *const RawVariant,
        ) -> HRESULT;

        let mut name: Vec<u16> = "ImageQuality\0".encode_utf16().collect();
        let prop = RawPropBag2 {
            dw_type: PROPBAG2_TYPE_DATA,
            vt: VT_R4,
            cf_type: 0,
            dw_hint: 0,
            pstr_name: name.as_mut_ptr(),
            clsid: GUID::zeroed(),
        };
        let val = RawVariant {
            vt: VT_R4,
            w_reserved1: 0,
            w_reserved2: 0,
            w_reserved3: 0,
            data: RawVariantData { flt_val: quality },
        };
        let raw = bag.as_raw();
        let vtbl = unsafe { *raw.cast::<*const *const core::ffi::c_void>() };
        let write_fn: WriteFn =
            unsafe { std::mem::transmute::<*const core::ffi::c_void, WriteFn>(*vtbl.add(4)) };
        unsafe { write_fn(raw, 1, &prop, &val) }.ok()
    }

    fn read_stream_bytes(stream: &IStream) -> Option<Vec<u8>> {
        let mut stat = STATSTG::default();
        unsafe { stream.Stat(&mut stat, STATFLAG_NONAME) }.ok()?;
        if stat.cbSize == 0 || stat.cbSize > crate::gemma::IMAGE_MAX_BYTES {
            return None;
        }
        let total = usize::try_from(stat.cbSize).ok()?;
        unsafe { stream.Seek(0, STREAM_SEEK_SET, None) }.ok()?;
        let mut out = vec![0_u8; total];
        let mut offset = 0usize;
        while offset < total {
            let chunk = u32::try_from(total - offset).unwrap_or(u32::MAX);
            let mut read = 0_u32;
            let hr =
                unsafe { stream.Read(out[offset..].as_mut_ptr().cast(), chunk, Some(&mut read)) };
            if hr.is_err() || read == 0 {
                return None;
            }
            offset += read as usize;
        }
        Some(out)
    }

    fn thumbnail_inner(bytes: &[u8]) -> Option<Vec<u8>> {
        let expected_kind = super::sniff(bytes)?;
        let _ = u32::try_from(bytes.len()).ok()?;
        let factory: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .ok()?;
        let in_stream = unsafe { SHCreateMemStream(Some(bytes)) }?;
        let decoder = unsafe {
            factory.CreateDecoderFromStream(&in_stream, ptr::null(), WICDecodeMetadataCacheOnDemand)
        }
        .ok()?;
        let container = unsafe { decoder.GetContainerFormat() }.ok()?;
        if container != expected_container(expected_kind) {
            return None;
        }
        if unsafe { decoder.GetFrameCount() }.ok()? != 1 {
            return None;
        }
        let frame = unsafe { decoder.GetFrame(0) }.ok()?;
        let (mut width, mut height) = (0_u32, 0_u32);
        unsafe { frame.GetSize(&mut width, &mut height) }.ok()?;
        if width == 0
            || height == 0
            || u64::from(width).checked_mul(u64::from(height))? > MAX_INPUT_PIXELS
        {
            return None;
        }

        let (out_w, out_h, source): (u32, u32, IWICBitmapSource) = if width > THUMBNAIL_SIDE
            || height > THUMBNAIL_SIDE
        {
            let (sw, sh) = scaled_dimensions(width, height, THUMBNAIL_SIDE);
            let scaler = unsafe { factory.CreateBitmapScaler() }.ok()?;
            unsafe { scaler.Initialize(&frame, sw, sh, WICBitmapInterpolationModeFant) }.ok()?;
            (sw, sh, scaler.cast().ok()?)
        } else {
            (width, height, frame.cast().ok()?)
        };

        let (has_alpha, bgra_source) = source_has_alpha(&factory, &source, out_w, out_h)?;
        let opaque = !has_alpha;
        let out_container = if opaque {
            GUID_ContainerFormatJpeg
        } else {
            GUID_ContainerFormatPng
        };
        let out_stream = unsafe { SHCreateMemStream(None) }?;
        let encoder = unsafe { factory.CreateEncoder(&out_container, ptr::null()) }.ok()?;
        unsafe { encoder.Initialize(&out_stream, WICBitmapEncoderNoCache) }.ok()?;

        let mut frame_encode: Option<IWICBitmapFrameEncode> = None;
        let mut props: Option<IPropertyBag2> = None;
        unsafe { encoder.CreateNewFrame(&mut frame_encode, &mut props) }.ok()?;
        let frame_encode = frame_encode?;
        if let Some(bag) = props.as_ref().filter(|_| opaque) {
            set_jpeg_quality(bag, JPEG_QUALITY).ok()?;
        }
        unsafe { frame_encode.Initialize(props.as_ref()) }.ok()?;
        unsafe { frame_encode.SetSize(out_w, out_h) }.ok()?;

        let mut target_fmt = if opaque {
            GUID_WICPixelFormat24bppBGR
        } else {
            GUID_WICPixelFormat32bppBGRA
        };
        unsafe { frame_encode.SetPixelFormat(&mut target_fmt) }.ok()?;
        let encode_source = if !opaque
            && target_fmt == GUID_WICPixelFormat32bppBGRA
            && let Some(bgra) = bgra_source
        {
            bgra
        } else if unsafe { source.GetPixelFormat() }.ok()? == target_fmt {
            source
        } else {
            convert_source(&factory, &source, &target_fmt)?
        };
        unsafe { frame_encode.WriteSource(&encode_source, ptr::null()) }.ok()?;
        unsafe { frame_encode.Commit() }.ok()?;
        unsafe { encoder.Commit() }.ok()?;
        read_stream_bytes(&out_stream)
    }

    pub(super) fn thumbnail(bytes: &[u8]) -> Option<Vec<u8>> {
        let _com = ComGuard::init()?;
        thumbnail_inner(bytes)
    }

    #[cfg(test)]
    pub(super) fn dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
        let _com = ComGuard::init()?;
        let _ = u32::try_from(bytes.len()).ok()?;
        let factory: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .ok()?;
        let stream = unsafe { SHCreateMemStream(Some(bytes)) }?;
        let decoder = unsafe {
            factory.CreateDecoderFromStream(&stream, ptr::null(), WICDecodeMetadataCacheOnDemand)
        }
        .ok()?;
        let frame = unsafe { decoder.GetFrame(0) }.ok()?;
        let (mut w, mut h) = (0_u32, 0_u32);
        unsafe { frame.GetSize(&mut w, &mut h) }.ok()?;
        Some((w, h))
    }

    #[cfg(test)]
    pub(super) fn has_non_opaque_alpha(bytes: &[u8]) -> Option<bool> {
        let _com = ComGuard::init()?;
        let _ = u32::try_from(bytes.len()).ok()?;
        let factory: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .ok()?;
        let stream = unsafe { SHCreateMemStream(Some(bytes)) }?;
        let decoder = unsafe {
            factory.CreateDecoderFromStream(&stream, ptr::null(), WICDecodeMetadataCacheOnDemand)
        }
        .ok()?;
        let frame = unsafe { decoder.GetFrame(0) }.ok()?;
        let (mut w, mut h) = (0_u32, 0_u32);
        unsafe { frame.GetSize(&mut w, &mut h) }.ok()?;
        let source: IWICBitmapSource = frame.cast().ok()?;
        let (has_alpha, _) = source_has_alpha(&factory, &source, w, h)?;
        Some(has_alpha)
    }
}

pub(super) fn thumbnail(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return None;
    }
    #[cfg(any(target_os = "macos", windows))]
    return native::thumbnail(bytes);
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn imageio_decodes_heic_heif_and_webp_with_original_limits() {
        use std::{fs, process::Command};
        let root = std::env::temp_dir().join(format!("lumen-image-decode-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let ppm = root.join("colors.ppm");
        fs::write(&ppm, b"P6\n2 2\n255\n\xff\0\0\0\xff\0\0\0\xff\xff\xff\xff").unwrap();
        let png = root.join("colors.png");
        let heic = root.join("colors.heic");
        let sips = |options: &[&str], source: &Path, dest: &Path| {
            let output = Command::new("/usr/bin/sips")
                .args(options)
                .arg(source)
                .arg("--out")
                .arg(dest)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            fs::read(dest).unwrap()
        };
        let png_bytes = sips(&["-s", "format", "png"], &ppm, &png);
        let heic_bytes = sips(&["-s", "format", "heic"], &png, &heic);
        assert_eq!(sniff(&heic_bytes), Some(ImageKind::Heic));
        let mut heif = heic_bytes.clone();
        let end = u32::from_be_bytes(heif[..4].try_into().unwrap()) as usize;
        heif[8..12].copy_from_slice(b"mif1");
        for brand in heif[16..end].as_chunks_mut::<4>().0 {
            if matches!(&*brand, b"heic" | b"heix") {
                brand.copy_from_slice(b"mif1");
            }
        }
        assert_eq!(sniff(&heif), Some(ImageKind::Heif));
        // Lossless 2x2 WebP of the same colors, generated with cwebp.
        let webp = b"RIFF\x2c\0\0\0WEBPVP8L\x1f\0\0\0\x2f\x01\x40\0\0\x1f\x20\x10\x48\xde\x1f\x3a\x8d\xf9\x17\x10\x14\xfc\x1f\xdd\xfc\x47\x64\x0f\xe0\x06\x0c\x11\xfd\x0f\x01\0";
        for bytes in [heic_bytes.as_slice(), &heif, webp, &png_bytes] {
            let scaled = thumbnail(bytes).expect("ImageIO should decode the opaque image");
            assert_eq!(sniff(&scaled), Some(ImageKind::Jpeg));
            assert_eq!(native::dimensions(&scaled), Some((2, 2)));
        }
        // Transparent 2x2 RGBA PNG must keep alpha as PNG instead of flattening to JPEG.
        let rgba = transparent_rgba_png_2x2();
        let alpha_scaled = thumbnail(&rgba).expect("ImageIO should decode the transparent PNG");
        assert_eq!(sniff(&alpha_scaled), Some(ImageKind::Png));
        assert_eq!(&alpha_scaled[16..24], &[0, 0, 0, 2, 0, 0, 0, 2]);

        let mut too_many_bytes = heic_bytes;
        too_many_bytes.resize(MAX_FILE_BYTES as usize + 1, 0);
        assert!(thumbnail(&too_many_bytes).is_none());
        let oversized = sips(&["-z", "5400", "6000"], &png, &root.join("big.png"));
        assert_eq!(&oversized[16..24], &[0, 0, 23, 112, 0, 0, 21, 24]);
        assert!(thumbnail(&oversized).is_none());
        // Two independently decodable frames in an animated WebP container.
        let mut animated = b"RIFF\x92\0\0\0WEBPVP8X\x0a\0\0\0\x02\0\0\0\x01\0\0\x01\0\0ANIM\x06\0\0\0\xff\xff\xff\xff\0\0ANMF\x38\0\0\0\0\0\0\0\0\0\x01\0\0\x01\0\0\x64\0\0\x02".to_vec();
        animated.extend_from_slice(&webp[12..]);
        animated.extend_from_slice(b"ANMF\x26\0\0\0\0\0\0\0\0\0\x01\0\0\x01\0\0\x64\0\0\0VP8L\x0e\0\0\0\x2f\x01\x40\0\0\x07\x10\x11\xfd\x0f\x44\x44\xff\x03");
        assert_eq!(animated.len(), 154);
        assert!(thumbnail(&animated).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn wic_decodes_and_scales_within_limits() {
        let opaque = make_opaque_rgb_png(600, 400);
        let jpeg = thumbnail(&opaque).expect("WIC should decode and scale opaque PNG to JPEG");
        assert_eq!(sniff(&jpeg), Some(ImageKind::Jpeg));
        assert_eq!(native::dimensions(&jpeg), Some((512, 341)));

        let rgba = transparent_rgba_png_2x2();
        let alpha_png = thumbnail(&rgba).expect("WIC should decode transparent PNG");
        assert_eq!(sniff(&alpha_png), Some(ImageKind::Png));
        assert_eq!(native::dimensions(&alpha_png), Some((2, 2)));
        assert_eq!(native::has_non_opaque_alpha(&alpha_png), Some(true));

        let mut too_many_bytes = opaque;
        too_many_bytes.resize(MAX_FILE_BYTES as usize + 1, 0);
        assert!(thumbnail(&too_many_bytes).is_none());

        let too_many_pixels = make_1bpp_png(6000, 5400);
        assert!(too_many_pixels.len() as u64 <= MAX_FILE_BYTES);
        assert!(thumbnail(&too_many_pixels).is_none());

        assert!(thumbnail(b"").is_none());
        assert!(thumbnail(b"not an image at all").is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn synthetic_png_fixtures_scale_and_enforce_pixel_limit_on_macos() {
        let opaque = make_opaque_rgb_png(600, 400);
        let jpeg = thumbnail(&opaque).expect("ImageIO should decode synthetic opaque PNG");
        assert_eq!(sniff(&jpeg), Some(ImageKind::Jpeg));
        assert_eq!(native::dimensions(&jpeg), Some((512, 341)));

        let too_many_pixels = make_1bpp_png(6000, 5400);
        assert!(too_many_pixels.len() as u64 <= MAX_FILE_BYTES);
        assert!(thumbnail(&too_many_pixels).is_none());
    }

    #[test]
    fn sniff_identifies_supported_image_headers_cross_platform() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\nxxxx"), Some(ImageKind::Png));
        assert_eq!(sniff(b"\xff\xd8\xff\xe0xxxx"), Some(ImageKind::Jpeg));
        assert_eq!(sniff(b"RIFF\x10\0\0\0WEBPVP8 "), Some(ImageKind::Webp));
        assert_eq!(sniff(b"not-an-image"), None);
    }

    #[cfg(any(target_os = "macos", windows))]
    fn make_opaque_rgb_png(width: u32, height: u32) -> Vec<u8> {
        let mut raw = Vec::with_capacity((1 + width as usize * 3) * height as usize);
        for y in 0..height {
            raw.push(0);
            for x in 0..width {
                raw.extend_from_slice(&[(x % 255) as u8, (y % 255) as u8, 128]);
            }
        }
        encode_png_ihdr_idat(width, height, 8, 2, &raw)
    }

    #[cfg(any(target_os = "macos", windows))]
    fn make_1bpp_png(width: u32, height: u32) -> Vec<u8> {
        let row_bytes = (width as usize).div_ceil(8);
        let raw = vec![0_u8; (1 + row_bytes) * height as usize];
        encode_png_ihdr_idat(width, height, 1, 0, &raw)
    }

    #[cfg(any(target_os = "macos", windows))]
    fn transparent_rgba_png_2x2() -> Vec<u8> {
        // Two scanlines of 2x2 8-bit RGBA: transparent red + opaque green, blue + half-alpha white.
        let raw: [u8; 18] = [
            0, 255, 0, 0, 0, 0, 255, 0, 255, // row 0
            0, 0, 0, 255, 255, 255, 255, 255, 128, // row 1
        ];
        encode_png_ihdr_idat(2, 2, 8, 6, &raw)
    }

    #[cfg(any(target_os = "macos", windows))]
    fn encode_png_ihdr_idat(
        width: u32,
        height: u32,
        bit_depth: u8,
        color_type: u8,
        raw: &[u8],
    ) -> Vec<u8> {
        let crc32 = |data: &[u8]| -> u32 {
            let mut crc = 0xffff_ffff_u32;
            for &byte in data {
                crc ^= byte as u32;
                for _ in 0..8 {
                    crc = (crc >> 1) ^ (0xedb8_8320 & (0_u32.wrapping_sub(crc & 1)));
                }
            }
            !crc
        };
        let adler32 = |data: &[u8]| -> u32 {
            let (mut s1, mut s2) = (1_u32, 0_u32);
            for &byte in data {
                s1 = (s1 + byte as u32) % 65521;
                s2 = (s2 + s1) % 65521;
            }
            (s2 << 16) | s1
        };
        let chunk = |out: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]| {
            out.extend_from_slice(&(body.len() as u32).to_be_bytes());
            let start = out.len();
            out.extend_from_slice(tag);
            out.extend_from_slice(body);
            out.extend_from_slice(&crc32(&out[start..]).to_be_bytes());
        };
        let mut zlib = vec![0x78, 0x01];
        if raw.is_empty() {
            zlib.extend_from_slice(&[0x01, 0, 0, 0xff, 0xff]);
        } else {
            let total_blocks = raw.chunks(65_535).len();
            for (idx, block) in raw.chunks(65_535).enumerate() {
                let bfinal = u8::from(idx + 1 == total_blocks);
                zlib.push(bfinal);
                let len = block.len() as u16;
                zlib.extend_from_slice(&len.to_le_bytes());
                zlib.extend_from_slice(&(!len).to_le_bytes());
                zlib.extend_from_slice(block);
            }
        }
        zlib.extend_from_slice(&adler32(raw).to_be_bytes());

        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[bit_depth, color_type, 0, 0, 0]);

        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        chunk(&mut png, b"IHDR", &ihdr);
        chunk(&mut png, b"IDAT", &zlib);
        chunk(&mut png, b"IEND", &[]);
        png
    }
}

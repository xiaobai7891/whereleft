//! Name and icon of a program, the way File Explorer shows them.

use std::path::Path;

use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject,
    GetDIBits, GetObjectW, HBITMAP,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_FileDescription;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    IShellItem2, IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY,
};
use windows::core::{HSTRING, Interface};

/// Rows from top to bottom, 4 bytes per pixel: blue, green, red and alpha, colours already multiplied by it.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// The calling thread needs COM.
pub fn describe(exe: &Path, size: u32) -> (Option<String>, Option<Image>) {
    unsafe {
        let path = HSTRING::from(exe.as_os_str());
        let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem2>(&path, None) else {
            return (None, None);
        };
        let name = item.GetString(&PKEY_FileDescription).ok().and_then(|text| {
            let name = text.to_string().ok();
            CoTaskMemFree(Some(text.0.cast_const().cast()));
            name.map(|name| name.trim().to_string()).filter(|name| !name.is_empty())
        });
        let size = SIZE { cx: size as i32, cy: size as i32 };
        let bitmap =
            item.cast::<IShellItemImageFactory>().and_then(|factory| factory.GetImage(size, SIIGBF_ICONONLY));
        let image = bitmap.ok().and_then(|bitmap| {
            let image = pixels(bitmap);
            let _ = DeleteObject(bitmap.into());
            image
        });
        (name, image)
    }
}

unsafe fn pixels(bitmap: HBITMAP) -> Option<Image> {
    let mut info = BITMAP::default();
    unsafe {
        if GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some((&raw mut info).cast())) == 0 {
            return None;
        }
        let (width, height) = (info.bmWidth as u32, info.bmHeight as u32);
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        let mut format = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: info.bmWidth,
                // negative: from top to bottom
                biHeight: -info.bmHeight,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = CreateCompatibleDC(None);
        let buffer = Some(pixels.as_mut_ptr().cast());
        let lines = GetDIBits(dc, bitmap, 0, height, buffer, &mut format, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        // the shell hands out plain colours
        for pixel in pixels.as_chunks_mut::<4>().0 {
            let alpha = pixel[3] as u32;
            for color in &mut pixel[..3] {
                *color = (*color as u32 * alpha / 255) as u8;
            }
        }
        (lines == info.bmHeight).then_some(Image { width, height, pixels })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

    #[test]
    fn a_program_has_a_name_and_a_transparent_icon() {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.unwrap();
        let (name, icon) = describe(Path::new(r"C:\Windows\regedit.exe"), 20);
        assert!(!name.unwrap().is_empty());
        let icon = icon.unwrap();
        assert_eq!((icon.width, icon.height, icon.pixels.len()), (20, 20, 1600));
        let pixels: Vec<&[u8]> = icon.pixels.chunks(4).collect();
        assert!(pixels.iter().any(|p| p[3] == 0) && pixels.iter().any(|p| p[3] == 255));
        assert!(pixels.iter().all(|p| p[..3].iter().all(|color| *color <= p[3])));

        assert_eq!(describe(Path::new(r"C:\nope\none.exe"), 20), (None, None));
    }
}

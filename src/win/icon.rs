//! Name and icon of a program, the way File Explorer shows them.

use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Foundation::{S_OK, SIZE};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject,
    GetDIBits, GetObjectW, HBITMAP,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_FileDescription;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    IShellItem2, IShellItemImageFactory, SHCreateItemFromParsingName, SHDefExtractIconW, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
use windows::core::{HRESULT, HSTRING, Interface, Result};

const E_PENDING: HRESULT = HRESULT(0x8000_000a_u32 as i32);

/// Rows from top to bottom, 4 bytes per pixel: blue, green, red and alpha, colours already multiplied by it.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

fn item(path: &Path) -> Result<IShellItem2> {
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None) }
}

/// The icon of any file or folder. The calling thread needs COM.
pub fn of(path: &Path, size: u32) -> Option<Image> {
    image(&item(path).ok()?, size)
}

/// The calling thread needs COM.
pub fn describe(exe: &Path, size: u32) -> (Option<String>, Option<Image>) {
    let Ok(item) = item(exe) else { return (None, None) };
    let name = unsafe { item.GetString(&PKEY_FileDescription) }.ok().and_then(|text| {
        let name = unsafe { text.to_string() }.ok();
        unsafe { CoTaskMemFree(Some(text.0.cast_const().cast())) };
        name.map(|name| name.trim().to_string()).filter(|name| !name.is_empty())
    });
    (name, image(&item, size))
}

fn image(item: &IShellItem2, size: u32) -> Option<Image> {
    unsafe {
        let size = SIZE { cx: size as i32, cy: size as i32 };
        let bitmap = item.cast::<IShellItemImageFactory>().and_then(|factory| {
            let mut image = factory.GetImage(size, SIIGBF_ICONONLY);
            // now and then the shell says that it is not ready yet, and is when asked again
            for _ in 0..20 {
                if !matches!(&image, Err(error) if error.code() == E_PENDING) {
                    break;
                }
                sleep(Duration::from_millis(10));
                image = factory.GetImage(size, SIIGBF_ICONONLY);
            }
            image
        });
        bitmap.ok().and_then(|bitmap| {
            let image = pixels(bitmap);
            let _ = DeleteObject(bitmap.into());
            image
        })
    }
}

/// One of the icons in a program, a library or an icon file. A negative `index` is the number it has there.
pub fn from_file(file: &Path, index: i32, size: u32) -> Option<Image> {
    let mut icon = HICON::default();
    unsafe {
        let file = HSTRING::from(file.as_os_str());
        // S_FALSE: there is no such icon
        if SHDefExtractIconW(&file, index, 0, Some(&mut icon), None, size) != S_OK {
            return None;
        }
        let mut info = ICONINFO::default();
        let image = GetIconInfo(icon, &mut info).ok().and_then(|()| {
            let mut image = plain_pixels(info.hbmColor);
            if let Some(image) = &mut image
                && image.pixels.chunks(4).all(|pixel| pixel[3] == 0)
                && let Some(mask) = plain_pixels(info.hbmMask)
            {
                // icons from long ago say in a picture of its own which parts can be seen: the black ones
                for (pixel, mask) in image.pixels.chunks_mut(4).zip(mask.pixels.chunks(4)) {
                    pixel[3] = !mask[0];
                }
            }
            let _ = DeleteObject(info.hbmColor.into());
            let _ = DeleteObject(info.hbmMask.into());
            image
        });
        let _ = DestroyIcon(icon);
        image.map(premultiplied)
    }
}

unsafe fn pixels(bitmap: HBITMAP) -> Option<Image> {
    // the shell hands out plain colours
    unsafe { plain_pixels(bitmap) }.map(premultiplied)
}

fn premultiplied(mut image: Image) -> Image {
    for pixel in image.pixels.as_chunks_mut::<4>().0 {
        let alpha = pixel[3] as u32;
        for color in &mut pixel[..3] {
            *color = (*color as u32 * alpha / 255) as u8;
        }
    }
    image
}

unsafe fn plain_pixels(bitmap: HBITMAP) -> Option<Image> {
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

    #[test]
    fn many_at_once_all_get_theirs() {
        let ask = || {
            let _com = crate::win::Com::start();
            (0..60).filter(|_| describe(Path::new(r"C:\Windows\regedit.exe"), 32).1.is_none()).count()
        };
        let missing: usize = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..16).map(|_| scope.spawn(ask)).collect();
            threads.into_iter().map(|thread| thread.join().unwrap()).sum()
        });
        assert_eq!(missing, 0);
    }

    #[test]
    fn icons_can_be_taken_out_of_a_file() {
        let library = Path::new(r"C:\Windows\System32\shell32.dll");
        let [folder, by_number] = [3, -4].map(|index| from_file(library, index, 32).unwrap());
        assert_eq!((folder.width, folder.height, folder.pixels.len()), (32, 32, 4096));
        assert!(folder.pixels.chunks(4).any(|p| p[3] == 0) && folder.pixels.chunks(4).any(|p| p[3] > 200));
        assert!(folder.pixels.chunks(4).all(|p| p[..3].iter().all(|color| *color <= p[3])));
        assert_eq!(folder, by_number);
        assert_eq!(from_file(library, 99_999, 32), None);
        assert_eq!(from_file(Path::new(r"C:\nope.ico"), 0, 32), None);
    }
}

### Fixes

- Exports of photos taken above ISO 65,535 no longer state a wrong ISO. They write 65,535 and keep the camera's real value in the fields EXIF has for it. Rawtonic also shows the real value where the original states it in those fields; photos already in the library keep the value read at import.

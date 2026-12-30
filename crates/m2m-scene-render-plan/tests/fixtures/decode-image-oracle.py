"""Independent test-only decoder. Reads exact encoded texture bytes on stdin.

Pillow/libjpeg-turbo & libpng/PNG paths independent of Rust's png/zune-jpeg.
Outputs JSON metadata line + raw straight RGBA8 row-major bytes. No network,
orientation or ICC transforms. This script never runs in the application.
"""
import io
import json
import sys
import PIL
from PIL import Image, features

with Image.open(io.BytesIO(sys.stdin.buffer.read())) as im:
    im.load()
    rgb = im.convert("RGBA")
    header = {
        "size": list(im.size),
        "format": im.format,
        "mode": im.mode,
        "pillow": PIL.__version__,
        "libjpeg_turbo": features.version_feature("libjpeg_turbo"),
        "sha_source_mode": im.getbands(),
    }
    sys.stdout.buffer.write(json.dumps(header).encode() + b"\n")
    sys.stdout.buffer.write(rgb.tobytes())

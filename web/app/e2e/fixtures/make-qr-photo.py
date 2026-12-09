"""La photo d'un QR code d'inscription TOTP (`web/app/e2e/run.mjs`,
scénario « code 2FA : la photo d'un QR code ») : 8 Mpx, flou, penché, bruité,
comme une photo d'écran au téléphone — jsQR ne la lit pas en pleine
résolution. `pip install "qrcode[pil]"`, puis `python make-qr-photo.py`."""
import random
import qrcode
from PIL import Image, ImageDraw, ImageFilter

URI = "otpauth://totp/Forge%20e2e:qr-e2e@example.com?secret=JBSWY3DPEHPK3PXP&issuer=Forge%20e2e"
random.seed(7)
qr = qrcode.make(URI, box_size=10, border=4).convert("L")
W, H = 3264, 2448
photo = Image.new("L", (W, H))
d = ImageDraw.Draw(photo)
for y in range(H):
    d.line([(0, y), (W, y)], fill=int(150 + 60 * y / H))
side = int(W * 0.32)
q = qr.resize((side, side), Image.NEAREST).point(lambda v: 40 if v < 128 else 215).rotate(6, expand=True, fillcolor=215)
photo.paste(q, ((W - q.width) // 2 + 150, (H - q.height) // 2 - 100))
photo = photo.filter(ImageFilter.GaussianBlur(6))
px = photo.load()
for _ in range(W * H // 8):
    x, y = random.randrange(W), random.randrange(H)
    px[x, y] = max(0, min(255, px[x, y] + random.randint(-14, 14)))
photo.save("qr-photo.jpg", quality=60)

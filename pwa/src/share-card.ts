// Draw only the public installation artwork and fixed copy. Never capture the
// page, which can contain a private invitation, names or a computer address.
export async function renderCard(home: string, preview: boolean, zh: boolean) {
  const icon = new Image(), code = new Image();
  icon.src = "./icon-192.png";
  code.src = preview ? "./install-dev.svg" : "./install.svg";
  await Promise.all([icon.decode(), code.decode()]);

  const canvas = document.createElement("canvas");
  canvas.width = 1080;
  canvas.height = 1440;
  const ctx = canvas.getContext("2d", { alpha: false });
  if (!ctx) throw Error("Canvas unavailable");
  const ink = "#092f30", mint = "#83f2d4", paper = "#f1faf7";
  const label = (text: string, x: number, y: number, size: number, max: number,
                 color: string, weight = 500, center = false) => {
    ctx.textAlign = center ? "center" : "left";
    ctx.font = weight + " " + size + 'px system-ui, "PingFang SC", "Microsoft YaHei", sans-serif';
    ctx.fillStyle = color;
    ctx.fillText(text, x, y, max);
  };
  const sky = ctx.createLinearGradient(0, 0, 0, 990);
  sky.addColorStop(0, "#061b24");
  sky.addColorStop(1, "#07584f");
  ctx.fillStyle = sky;
  ctx.fillRect(0, 0, 1080, 1440);
  // A few connected nodes frame the code without entering its white border.
  for (const path of [
    [[-20, 490], [118, 381], [193, 621], [51, 728], [-20, 490]],
    [[1110, 118], [981, 286], [939, 184], [978, 63], [1110, 118]],
    [[1100, 598], [953, 492], [895, 704], [1079, 789]],
  ]) {
    ctx.beginPath();
    for (const [x, y] of path) ctx.lineTo(x, y);
    ctx.strokeStyle = "#85fbe651";
    ctx.lineWidth = 3;
    ctx.stroke();
    for (const [x, y] of path) {
      ctx.beginPath();
      ctx.arc(x, y, 9, 0, 2 * Math.PI);
      ctx.fillStyle = "#5ecbb9";
      ctx.fill();
    }
  }
  ctx.drawImage(icon, 66, 47, 86, 86);
  label("Mesh Talk", 174, 110, 58, 420, "white", 750);
  label(preview ? (zh ? "预览版" : "Preview") : (zh ? "局域网加密聊天" : "Encrypted LAN chat"),
    532, 106, 36, 374, mint, 600);
  label(zh ? "用相机扫码打开网页版" : "Scan to open the web app",
    540, 218, 58, 966, "white", 700, true);

  // The bundled SVGs have 41 and 45 modules including four white modules
  // per edge. Keep an integer number of pixels per module on the PNG.
  const size = preview ? 540 : 574;
  ctx.fillStyle = "white";
  ctx.beginPath();
  ctx.roundRect(240, 253, 600, 600, 32);
  ctx.fill();
  ctx.drawImage(code, (1080 - size) / 2, 553 - size / 2, size, size);
  if (preview) {
    const url = new URL(home);
    label(url.host, 540, 904, 38, 1012, mint, 550, true);
    label(url.pathname, 540, 949, 38, 990, mint, 550, true);
  } else label(home, 540, 925, 42, 994, mint, 550, true);

  ctx.fillStyle = paper;
  ctx.fillRect(0, 989, 1080, 451);
  function step(n: string, y: number, title: string, line: string, next: string) {
    label(n, 54, y, 36, 65, "#08745f", 750);
    label(title, 134, y, 44, 902, ink, 700);
    label(line, 134, y + 56, 37, 894, ink);
    label(next, 134, y + 105, 37, 894, ink);
  }
  step("01", 1057, zh ? "图片就在这部手机上？" : "Already on your phone?",
    zh ? "在相册打开图片，尝试长按识别二维码。" : "Save the image. Try pressing and holding the code.",
    zh ? "也可以在浏览器输入上方网址。" : "Or type the address above in your browser.");
  step("02", 1233, zh ? "首次连接需要电脑版" : "Use a computer for initial setup",
    zh ? "在电脑版登录，选择「连接手机」。" : "Sign in on desktop and choose Connect a phone.",
    zh ? "用手机扫描电脑上显示的私密配对码。" : "Scan the private code shown on your computer.");
  label(zh ? "这张图只打开应用，不能授权登录。" : "This image opens the app only. It cannot link an account.",
    540, 1409, 33, 982, "#136452", 600, true);

  try {
    return await new Promise<Blob>((resolve, reject) =>
      canvas.toBlob(blob => blob ? resolve(blob) : reject(Error("PNG unavailable")), "image/png"));
  } finally {
    canvas.width = canvas.height = 0;
  }
}

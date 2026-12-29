// Makes a pasted picture small enough to send to a cogent (guests/cogent.rs). Drawing it
// again also drops its metadata, and of a GIF only the first frame is left.
const KINDS = ["image/png", "image/jpeg", "image/webp", "image/gif"];
/** The most characters of base64 that a cogent takes. */
export const MOST = 160 * 1024;
/** The largest file and the most pixels that are decoded here. */
const LARGEST = 20 * 1024 * 1024, PIXELS = 50_000_000;
/** Longest sides and JPEG qualities, the best first. Text stays readable longer with a lower
 *  quality than with fewer pixels. */
const SIDES = [2000, 1600, 1280, 1024, 768], QUALITIES = [0.85, 0.7, 0.55];
export const UNSUPPORTED = "I can only look at PNG, JPEG, WebP and GIF pictures.";
export const TOO_LARGE = "That picture is too large for me. Please paste a smaller one, or a part of it.";
const UNREADABLE = "I could not read that picture.";

/** `{type, data, canvas}` of the picture in `file`, `canvas` being what is sent. It fails
 *  with what to tell the person. */
export async function prepare(file) {
  if (!KINDS.includes(file.type)) throw new Error(UNSUPPORTED);
  if (file.size > LARGEST) throw new Error(TOO_LARGE);
  const image = await createImageBitmap(file).catch(() => { throw new Error(UNREADABLE); });
  try {
    if (image.width * image.height > PIXELS) throw new Error(TOO_LARGE);
    const canvas = document.createElement("canvas"), longest = Math.max(image.width, image.height);
    let tried;
    for (const side of SIDES) {
      const scale = Math.min(1, side / longest);
      if (scale === tried) continue;
      tried = scale;
      canvas.width = Math.max(1, Math.round(image.width * scale));
      canvas.height = Math.max(1, Math.round(image.height * scale));
      const context = canvas.getContext("2d");
      context.fillStyle = "#fff"; // JPEG has no transparency.
      context.fillRect(0, 0, canvas.width, canvas.height);
      context.drawImage(image, 0, 0, canvas.width, canvas.height);
      for (const quality of QUALITIES) {
        const url = canvas.toDataURL("image/jpeg", quality), data = url.slice(url.indexOf(",") + 1);
        if (data.length <= MOST) return { type: "image/jpeg", data, canvas };
      }
    }
    throw new Error(TOO_LARGE);
  } finally { image.close(); }
}

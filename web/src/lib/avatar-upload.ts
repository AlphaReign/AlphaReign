/** The longest side sent: enough for a small square, and quick on a phone's connection. */
const LONGEST = 1024

/**
 * A photo made smaller in the browser before it is sent. That also turns what only this browser can
 * read (HEIC in Safari) into a JPEG. When the browser cannot do it, the file goes as it is and the
 * server says what it thinks of it.
 */
export async function forUpload(file: File): Promise<Blob> {
  try {
    const picture = await createImageBitmap(file, { imageOrientation: 'from-image' })
    const scale = Math.min(1, LONGEST / Math.max(picture.width, picture.height))
    const canvas = document.createElement('canvas')
    canvas.width = Math.max(1, Math.round(picture.width * scale))
    canvas.height = Math.max(1, Math.round(picture.height * scale))
    canvas.getContext('2d')?.drawImage(picture, 0, 0, canvas.width, canvas.height)
    picture.close()
    // PNG keeps what is see-through; the server puts it on its own ground.
    const type = file.type === 'image/png' ? 'image/png' : 'image/jpeg'
    return (await new Promise<Blob | null>((done) => canvas.toBlob(done, type, 0.9))) ?? file
  } catch {
    return file
  }
}

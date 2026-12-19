import {
  downloadBlob as triggerBlobDownload,
  downloadBlobUrl,
} from "@myoxus/ui-facade";

export async function resourceUrlToBlob(
  url: string,
): Promise<Blob | undefined> {
  const buffer = await fetch(url).then((response) => response.arrayBuffer());

  if (!buffer) {
    console.warn("Could not get blob");
    return;
  }
  try {
    const { fileTypeFromBuffer } = await import("file-type");
    const type = await fileTypeFromBuffer(buffer);
    if (!type) {
      return;
    }
    const blob = new Blob([buffer], { type: type.mime });
    return blob;
  } catch (error) {
    console.error("Error converting resource to blob", error);
  }
  return;
}

export async function downloadBlob(blob: Blob, filename: string) {
  triggerBlobDownload(blob, filename);
}

export function downloadFile(url: string, filename: string) {
  downloadBlobUrl(url, filename, { target: "_blank" });
}

export async function downloadResourceWithUrl(url: string, filename: string) {
  // given input url may not have correct mime type
  const blob = await resourceUrlToBlob(url);
  if (!blob) return;

  await downloadBlob(blob, filename);
}

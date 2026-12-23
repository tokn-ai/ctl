import { useCallback, useState } from "react";
import { createPortal } from "react-dom";
import { ActionMenu } from "../../components/ui/ActionMenu";
import type { DownloadDestination, PreviewSnapshot } from "../../lib/types";
import { useLocale } from "../i18n/LocaleContext";

interface ImageProps {
  snapshot: PreviewSnapshot;
  disabled: boolean;
  on_download(destination: DownloadDestination): void;
  on_load(): void;
  on_copy_error(): void;
}

// WebKit needs the clipboard write to start during the menu gesture. Only
// Copy image converts to PNG. Download always preserves the original bytes.
async function copyImage(image: HTMLImageElement) {
  const png = new Promise<Blob>((resolve, reject) => {
    const canvas = document.createElement("canvas");
    canvas.width = image.naturalWidth;
    canvas.height = image.naturalHeight;
    const context = canvas.getContext("2d");
    if (!context) return reject();
    context.drawImage(image, 0, 0);
    canvas.toBlob((blob) => blob ? resolve(blob) : reject(), "image/png");
  });
  await navigator.clipboard.write([new ClipboardItem({ "image/png": png })]);
}

export function PreviewImage({ snapshot, disabled, on_download, on_load, on_copy_error }: ImageProps) {
  const { t } = useLocale();
  const [failed, setFailed] = useState<PreviewSnapshot | null>(null);
  const [menu, setMenu] = useState<{ image: HTMLImageElement; x: number; y: number } | null>(null);
  const close = useCallback(() => setMenu(null), []);
  if (failed === snapshot) return <div className="file-preview-message" role="alert">{t("files.image_failed")}</div>;
  return <div className="file-preview-image">
    <img src={snapshot.content} alt={snapshot.title} tabIndex={-1} onError={() => setFailed(snapshot)} onLoad={on_load}
      onContextMenu={(event) => {
        // The system menu cannot save the webview's data URL.
        event.preventDefault();
        event.stopPropagation();
        setMenu({ image: event.currentTarget, x: event.clientX, y: event.clientY });
      }} />
    {menu && createPortal(<ActionMenu class_name="file-preview-menu" label={snapshot.title}
      trigger={menu.image} point={menu} on_close={close} actions={[
        { icon: "download", title: t("files.download_image"), disabled, run: () => on_download("downloads") },
        { icon: "folder", title: t("files.download_folder"), disabled, run: () => on_download("choose_folder") },
        { icon: "copy", title: t("files.copy_image"), disabled: !navigator.clipboard?.write || typeof ClipboardItem === "undefined",
          run: () => void copyImage(menu.image).catch(on_copy_error) },
      ]} />, document.body)}
  </div>;
}

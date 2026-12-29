import { useEffect, useRef, type ReactNode } from "react";
import { useT } from "./i18n";
import "./setup.css";

/**
 * A modal dialog. Escape and the close button (「閉じる」) only call `close`: nothing is sent and the caller keeps
 * its input. Focus returns to `opener` when it closes.
 */
export default function Modal({ title, children, close, opener }: {
  title: string;
  children: ReactNode;
  close: () => void;
  opener: HTMLElement | null;
}) {
  const t = useT();
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const dialog = ref.current;
    dialog?.showModal();
    return () => {
      dialog?.close();
      queueMicrotask(() => opener?.focus());
    };
  }, []);
  return (
    <dialog ref={ref} className="setup-dialog" aria-label={title} onCancel={e => { e.preventDefault(); close(); }}>
      <div className="section-heading">
        <h2>{title}</h2>
        <button className="secondary" onClick={close}>{t("modal.close")}</button>
      </div>
      {children}
    </dialog>
  );
}

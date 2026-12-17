import type { ReactNode } from "react";
import Modal from "./Modal";

export interface CreateSiteModalProps {
  open: boolean;
  onClose: () => void;
  title?: string;
  children: ReactNode;
}

/**
 * Modal shell for the site creation form so the sites list remains above the fold.
 * Delegates backdrop, Escape handling, focus trapping, header, and scrolling to Modal.
 */
export function CreateSiteModal({
  open,
  onClose,
  title = "Create Site",
  children,
}: CreateSiteModalProps) {
  return (
    <Modal isOpen={open} onClose={onClose} title={title} size="3xl">
      {children}
    </Modal>
  );
}

export default CreateSiteModal;

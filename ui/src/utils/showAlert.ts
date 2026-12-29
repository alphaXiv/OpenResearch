import { toast, type ExternalToast } from "sonner";
import { errorText } from "@/utils/errorText";

export type ToastVariant = "success" | "info" | "warning" | "error";

export function showAlert(message: string, type: ToastVariant, options?: ExternalToast) {
  toast[type](message, {
    duration: type === "warning" || type === "error" ? Infinity : 5000,
    position: "top-center",
    closeButton: true,
    ...options,
  });
}

export function showSaveError(error: unknown) {
  showAlert(errorText(error), "error");
}

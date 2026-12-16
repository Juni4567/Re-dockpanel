import { useCallback, useState } from "react";
import {
  showGlobalNotification,
  type NotificationType,
} from "../context/NotificationContext";

export interface ActionFeedbackMessage {
  text: string;
  type: string;
}

const EMPTY_FEEDBACK: ActionFeedbackMessage = { text: "", type: "" };

/**
 * Normalize legacy inline banner type strings ("success" | "error" | "warning" | "warn" | "info")
 * into `NotificationContext`'s canonical `NotificationType`.
 */
export function normalizeFeedbackType(rawType: string): NotificationType {
  const normalized = rawType.trim().toLowerCase();
  if (normalized === "error" || normalized === "danger") return "error";
  if (normalized === "warn" || normalized === "warning") return "warn";
  if (normalized === "success" || normalized === "ok") return "success";
  return "info";
}

function mirrorToGlobalNotification(
  msg: ActionFeedbackMessage | null,
  category?: string,
) {
  if (!msg || !msg.text.trim()) return;
  showGlobalNotification(
    normalizeFeedbackType(msg.type),
    msg.text.trim(),
    undefined,
    undefined,
    category ? { category } : undefined,
  );
}

/**
 * Drop-in replacement for `useState({ text: "", type: "" })` that preserves the
 * page's inline status banner while also mirroring every non-empty feedback
 * message to the global `NotificationContext` toast stack (so operators see
 * confirmation even when scrolled below the top of long pages).
 */
export function useActionFeedback(category?: string) {
  const [message, setLocalMessage] = useState<ActionFeedbackMessage>(EMPTY_FEEDBACK);

  const setMessage = useCallback(
    (next: ActionFeedbackMessage | ((prev: ActionFeedbackMessage) => ActionFeedbackMessage)) => {
      if (typeof next === "function") {
        setLocalMessage((prev) => {
          const resolved = next(prev);
          mirrorToGlobalNotification(resolved, category);
          return resolved;
        });
      } else {
        setLocalMessage(next);
        mirrorToGlobalNotification(next, category);
      }
    },
    [category],
  );

  return [message, setMessage] as const;
}

/**
 * Nullable variant of `useActionFeedback` for pages whose state is
 * `{ text: string; type: string } | null`.
 */
export function useNullableActionFeedback(category?: string) {
  const [message, setLocalMessage] = useState<ActionFeedbackMessage | null>(null);

  const setMessage = useCallback(
    (
      next:
        | ActionFeedbackMessage
        | null
        | ((prev: ActionFeedbackMessage | null) => ActionFeedbackMessage | null),
    ) => {
      if (typeof next === "function") {
        setLocalMessage((prev) => {
          const resolved = next(prev);
          mirrorToGlobalNotification(resolved, category);
          return resolved;
        });
      } else {
        setLocalMessage(next);
        mirrorToGlobalNotification(next, category);
      }
    },
    [category],
  );

  return [message, setMessage] as const;
}

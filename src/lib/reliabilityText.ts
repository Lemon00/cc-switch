import type { TFunction } from "i18next";
import type { ReportText } from "./api/reliability";

export function reliabilityText(t: TFunction, message: ReportText): string {
  if (typeof message === "string") return message;
  return t(`reliability.messages.${message.key}`, {
    ...message.params,
    defaultValue: message.text,
  });
}

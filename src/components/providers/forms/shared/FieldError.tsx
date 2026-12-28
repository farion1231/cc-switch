import { cn } from "@/lib/utils";

interface FieldErrorProps {
  /** 出错输入框的元素 id */
  field: string;
  message?: string;
  className?: string;
}

/** 输入框下面的红字；没有错误时不占位置。输入框那边配 `fieldErrorProps`。 */
export function FieldError({ field, message, className }: FieldErrorProps) {
  if (!message) return null;
  return (
    <p
      id={`${field}-error`}
      className={cn("text-xs text-danger-text", className)}
    >
      {message}
    </p>
  );
}

/** 有错误时给输入框标红边，并让读屏念出下面的红字；没有错误时什么都不加。 */
export function fieldErrorProps(field: string, message?: string) {
  return message
    ? { "aria-invalid": true, "aria-describedby": `${field}-error` }
    : {};
}

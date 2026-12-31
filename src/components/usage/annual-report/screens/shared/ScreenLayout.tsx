import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

interface ScreenLayoutProps {
  headingId: string;
  title: ReactNode;
  titleClassName?: string;
  /** 页脚左侧的说明，右侧留给外壳的按钮 */
  note: ReactNode;
  children: ReactNode;
}

/** 每一屏的骨架：标题、占满剩余高度的内容、页脚说明 */
export function ScreenLayout({
  headingId,
  title,
  titleClassName,
  note,
  children,
}: ScreenLayoutProps) {
  return (
    <div className="flex h-full min-h-0 flex-col">
      <h2
        id={headingId}
        tabIndex={-1}
        className={cn(
          "shrink-0 text-balance text-[40px] font-bold leading-[1.2] tracking-[-0.01em] outline-none group-data-[density=compact]/report:text-[32px]",
          titleClassName,
        )}
      >
        {title}
      </h2>
      <div className="min-h-0 flex-1">{children}</div>
      {/* 外壳按钮高 48 / 40，右侧留出按钮的宽度 */}
      <p className="mt-5 flex h-12 shrink-0 items-center pr-[340px] text-[13px] leading-[1.4] text-[color:var(--ar-muted)] group-data-[density=compact]/report:mt-3.5 group-data-[density=compact]/report:h-10 group-data-[density=compact]/report:pr-[280px]">
        <span className="line-clamp-2">{note}</span>
      </p>
    </div>
  );
}

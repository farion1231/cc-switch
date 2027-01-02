import type { ComponentType } from "react";
import type { AnnualReportData } from "../annualReportTypes";
import { CalendarScreen } from "./CalendarScreen";
import { ClockScreen } from "./ClockScreen";
import { CoverScreen } from "./CoverScreen";
import { CraftScreen } from "./CraftScreen";
import { LineupScreen } from "./LineupScreen";
import { PortraitScreen } from "./PortraitScreen";
import { SealsScreen } from "./SealsScreen";
import { VolumeScreen } from "./VolumeScreen";

interface AnnualScreen {
  /** 屏名的文案 key：`usage.annualReport.shell.screens.<id>` */
  id: string;
  Component: ComponentType<{ report: AnnualReportData; headingId: string }>;
  /** 没有数据时整屏不出现 */
  hasData?: (report: AnnualReportData) => boolean;
}

const SCREENS: AnnualScreen[] = [
  { id: "cover", Component: CoverScreen },
  { id: "volume", Component: VolumeScreen },
  { id: "calendar", Component: CalendarScreen },
  {
    id: "clock",
    Component: ClockScreen,
    hasData: (report) => report.hours !== null,
  },
  { id: "lineup", Component: LineupScreen },
  {
    id: "craft",
    Component: CraftScreen,
    hasData: (report) => report.activity !== null,
  },
  {
    id: "seals",
    Component: SealsScreen,
    // 一枚都没点亮时不放空屏
    hasData: (report) => report.badges.lit > 0,
  },
  { id: "portrait", Component: PortraitScreen },
];

/** 这份报告有哪些屏，章节号就是它们在数组里的顺序 */
export function resolveAnnualScreens(report: AnnualReportData): AnnualScreen[] {
  return SCREENS.filter((screen) => screen.hasData?.(report) ?? true);
}

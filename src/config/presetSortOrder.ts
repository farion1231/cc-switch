/**
 * 预设在所属分类里的排序权重（赞助商等有排位约定的才登记）：按预设的 `name` 查。
 * 先按权重从小到大，权重相同再按显示名排；没登记的权重为 0。
 * 所以负数排在分类前面、正数排在后面，例如 -100 排最前、100 排最后。
 */
export const PRESET_SORT_WEIGHTS: Record<string, number> = {
  FastAIToken: 100,
};

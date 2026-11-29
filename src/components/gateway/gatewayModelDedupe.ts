import type {
  GatewayGroupMember,
  GatewayGroupModel,
  GatewayModel,
} from "@/types/gateway";

/** 组模型与成员归并使用的标准名称键。 */
export function gatewayModelDisplayKey(
  modelId: string,
  modelsById: Map<string, GatewayModel>,
): string {
  return (modelsById.get(modelId)?.displayName ?? modelId).trim();
}

/** 同一标准显示名在组内只保留一条；优先启用项，再按优先级。 */
export function canonicalGroupModels(
  groupModels: GatewayGroupModel[],
  modelsById: Map<string, GatewayModel>,
): GatewayGroupModel[] {
  const byName = new Map<string, GatewayGroupModel>();
  for (const groupModel of groupModels) {
    const model = modelsById.get(groupModel.modelId);
    const key = (model?.displayName ?? groupModel.modelId).trim();
    const current = byName.get(key);
    if (
      !current ||
      (!current.enabled && groupModel.enabled) ||
      (current.enabled === groupModel.enabled &&
        groupModel.priority < current.priority)
    ) {
      byName.set(key, groupModel);
    }
  }
  return [...byName.values()].sort((a, b) => a.priority - b.priority);
}

/** 同一标准显示名只保留一个模型 id，优先调用方传入的候选顺序。 */
export function canonicalModelOptions(
  groupModels: GatewayGroupModel[],
  modelsById: Map<string, GatewayModel>,
): { modelId: string; displayName: string }[] {
  return canonicalGroupModels(groupModels, modelsById)
    .filter((groupModel) => groupModel.enabled)
    .map((groupModel) => ({
      modelId: groupModel.modelId,
      displayName:
        modelsById.get(groupModel.modelId)?.displayName ?? groupModel.modelId,
    }));
}

/**
 * 把同名组模型合并成一条，并把成员迁到保留下来的组模型上。
 *
 * 旧数据或并发编辑可能留下两条同名组模型，或让成员指向已经删除的组模型：界面按
 * 名称只画一条或根本画不出成员，于是卡片显示“0 个供应商”，添加时又被全组判重
 * 挡住。这里按成员 offering 对应的统一模型恢复缺失的组模型，再按显示名归并所有
 * 成员；保存后数据库也会收敛为一条。
 */
export function reconcileGatewayGroupDraft(
  groupModels: GatewayGroupModel[],
  members: GatewayGroupMember[],
  modelsById: Map<string, GatewayModel>,
  options: {
    modelIdByOfferingId?: Map<string, string>;
    createGroupModel?: (modelId: string, priority: number) => GatewayGroupModel;
  } = {},
): {
  groupModels: GatewayGroupModel[];
  members: GatewayGroupMember[];
  changed: boolean;
} {
  const reconciled = [...canonicalGroupModels(groupModels, modelsById)];
  const targetByName = new Map(
    reconciled.map((groupModel) => [
      gatewayModelDisplayKey(groupModel.modelId, modelsById),
      groupModel.id,
    ]),
  );

  const byOffering = new Map<string, GatewayGroupMember>();
  for (const member of members) {
    const current = byOffering.get(member.offeringId);
    if (
      !current ||
      (!current.enabled && member.enabled) ||
      (current.enabled === member.enabled && member.priority < current.priority)
    ) {
      byOffering.set(member.offeringId, member);
    }
  }

  const groupModelById = new Map(
    groupModels.map((groupModel) => [groupModel.id, groupModel]),
  );
  const remapped = [...byOffering.values()]
    .sort((a, b) => a.priority - b.priority || a.id.localeCompare(b.id))
    .flatMap((member) => {
      const currentGroupModel = member.groupModelId
        ? groupModelById.get(member.groupModelId)
        : undefined;
      const modelId =
        currentGroupModel?.modelId ??
        options.modelIdByOfferingId?.get(member.offeringId);
      if (modelId === undefined || modelId === "") return [];
      const key = gatewayModelDisplayKey(modelId, modelsById);
      let target = targetByName.get(key);
      if (!target && options.createGroupModel) {
        const created = options.createGroupModel(modelId, reconciled.length);
        reconciled.push(created);
        target = created.id;
        targetByName.set(key, target);
      }
      return target ? [{ ...member, groupModelId: target }] : [];
    })
    .map((member, priority) => ({ ...member, priority }));

  const changed =
    reconciled.length !== groupModels.length ||
    remapped.length !== members.length ||
    remapped.some((member) => {
      const original = members.find((item) => item.id === member.id);
      return (
        !original ||
        original.groupModelId !== member.groupModelId ||
        original.priority !== member.priority ||
        original.enabled !== member.enabled
      );
    });

  return { groupModels: reconciled, members: remapped, changed };
}

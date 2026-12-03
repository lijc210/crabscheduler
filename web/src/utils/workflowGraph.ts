/** A workflow node as the graph helpers need it: an id plus its prerequisites. */
export interface StepNode {
  id: string
  dependsOn: string[]
}

/**
 * Group steps into execution layers: layer 0 holds the entry steps, and every
 * later layer only depends on earlier ones. Steps inside one layer can run in
 * parallel, which is what the workflow list renders with `∥`.
 *
 * Returns `null` when the dependencies form a cycle, so callers can show an
 * error instead of silently dropping steps.
 */
export function stepLayers<T extends StepNode>(steps: T[]): T[][] | null {
  const byId = new Map(steps.map((step) => [step.id, step]))
  const levels = new Map<string, number>()
  // Every relaxation pass can grow a level by at most one; more passes than
  // steps means the graph never settles, i.e. it contains a cycle.
  let settled = false
  for (let pass = 0; pass <= steps.length; pass++) {
    let changed = false
    for (const step of steps) {
      const level = step.dependsOn
        .filter((id) => id !== step.id && byId.has(id))
        .reduce((highest, id) => Math.max(highest, (levels.get(id) ?? 0) + 1), 0)
      if (levels.get(step.id) !== level) {
        levels.set(step.id, level)
        changed = true
      }
    }
    if (!changed) {
      settled = true
      break
    }
  }
  if (!settled) return null

  const layers: T[][] = []
  for (const step of steps) {
    const level = levels.get(step.id) ?? 0
    while (layers.length <= level) layers.push([])
    layers[level].push(step)
  }
  return layers
}

/** Topologically ordered steps, or `null` when the graph has a cycle. */
export function orderedSteps<T extends StepNode>(steps: T[]): T[] | null {
  const layers = stepLayers(steps)
  return layers ? layers.flat() : null
}

/** Display names of a step's prerequisites, resolved through `label`. */
export function dependencyLabels<T extends StepNode>(
  step: T,
  steps: T[],
  label: (step: T) => string,
): string[] {
  const byId = new Map(steps.map((candidate) => [candidate.id, candidate]))
  return step.dependsOn
    .map((id) => byId.get(id))
    .filter((candidate): candidate is T => Boolean(candidate))
    .map((candidate) => label(candidate) || '未命名步骤')
}

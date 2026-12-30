const registry = new Map<symbol, () => void>()

export function registerContextMenu(id: symbol, close: () => void): () => void {
  registry.set(id, close)
  return () => {
    registry.delete(id)
  }
}

export function notifyContextMenuOpened(id: symbol): void {
  for (const [otherId, close] of registry.entries()) {
    if (otherId !== id) {
      close()
    }
  }
}

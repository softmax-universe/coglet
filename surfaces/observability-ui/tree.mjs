/** Flush-left, full-width hierarchy navigator. Data is always rendered as text. */
export function createTree(rootEl, onSelect) {
  const pane = document.createElement('section');
  pane.className = 'obs-tree';
  pane.setAttribute('aria-label', 'Tree View');
  pane.hidden = true;
  rootEl.append(pane);
  return {
    element: pane,
    render(model) {
      pane.replaceChildren();
      if (!model) return;
      function branch(id, parent) {
        const n = model.nodes.get(id), kids = model.childrenMap.get(id) || [];
        const row = document.createElement('div');
        row.className = 'obs-tree-branch';
        const button = document.createElement('button');
        button.type = 'button'; button.className = 'obs-tree-row';
        button.dataset.nodeId = id;
        button.textContent = `${n.label} · ${n.kind}`;
        button.title = n.address;
        button.addEventListener('click', e => onSelect(id, e.shiftKey || e.metaKey || e.ctrlKey));
        row.append(button);
        if (kids.length) {
          const children = document.createElement('div');
          children.className = 'obs-tree-children';
          for (const k of kids) branch(k, children);
          row.append(children);
        }
        parent.append(row);
      }
      for (const id of [model.rootId, ...model.externals, ...model.substrates]) branch(id, pane);
    },
    destroy() { pane.remove(); },
  };
}

function validatePlugin(source) {
  let program;
  try {
    program = exports.parse(source, { sourceType: 'module', createImportExpressions: true }).program;
  } catch (error) {
    if (!error.loc) return [4, 1, 1];
    return [1, error.loc.line, error.loc.column + 1];
  }
  const pending = [program];
  while (pending.length) {
    const node = pending.pop();
    if (node.type === 'ImportDeclaration' || node.type === 'ImportExpression' ||
        node.type === 'ExportAllDeclaration' || (node.type === 'ExportNamedDeclaration' && node.source)) {
      return [2, node.loc.start.line, node.loc.start.column + 1];
    }
    for (const child of Object.values(node)) {
      if (Array.isArray(child)) {
        for (const item of child) if (item?.type) pending.push(item);
      } else if (child?.type) pending.push(child);
    }
  }
  const entry = program.body.some(node => node.type === 'ExportNamedDeclaration' &&
    node.declaration?.type === 'FunctionDeclaration' && !node.declaration.generator && node.declaration.id?.name === 'activate');
  return entry ? [0, 0, 0] : [3, 1, 1];
}

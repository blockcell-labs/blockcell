export function droppedZip(files: ArrayLike<File>): File {
  if (files.length !== 1) throw new Error('请一次拖入一个插件 ZIP 文件');
  const file = files[0];
  if (!/\.zip$/i.test(file.name) || !file.size) throw new Error('请选择非空的 ZIP 文件');
  if (file.size > 10 * 1024 * 1024) throw new Error('插件 ZIP 不能超过 10 MiB');
  return file;
}

export function readZip(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    const fail = () => reject(new Error('无法读取插件 ZIP，请重新选择文件'));
    reader.onerror = reader.onabort = fail;
    reader.onload = () => {
      const data = reader.result;
      if (typeof data !== 'string' || !data.includes(';base64,')) return fail();
      resolve(data.slice(data.indexOf(';base64,') + 8));
    };
    reader.readAsDataURL(droppedZip([file]));
  });
}

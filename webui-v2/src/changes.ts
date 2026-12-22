export function lineDiff(before: string | null, after: string) {
  const lines = (text: string) => text.match(/[^\n]*\n|[^\n]+$/g) || []
  const left = lines(before || ''), right = lines(after)
  if (left.length + right.length > 12000) return null
  let start = 0, endLeft = left.length, endRight = right.length
  while (start < endLeft && left[start] === right[start]) start++
  while (endLeft > start && endRight > start && left[endLeft-1] === right[endRight-1]) {endLeft--; endRight--}
  const height = endLeft - start, width = endRight - start + 1
  if ((height + 1) * width > 2000000) return null
  const lengths = new Uint16Array((height + 1) * width)
  for (let row = height - 1; row >= 0; row--) {
    for (let column = width - 2; column >= 0; column--) {
      const index = row * width + column
      lengths[index] = left[row + start] === right[column + start] ? 1 + lengths[index + width + 1] : Math.max(lengths[index + width], lengths[index + 1])
    }
  }
  const output = left.slice(0,start).map(line => ' ' + line)
  let oldLine = start, newLine = start
  while (oldLine < endLeft || newLine < endRight) {
    const index = (oldLine-start)*width + newLine-start
    if (oldLine < endLeft && newLine < endRight && left[oldLine] === right[newLine]) {
      output.push(' ' + left[oldLine++]); newLine++
    } else if (newLine === endRight || (oldLine < endLeft && lengths[index+width] >= lengths[index+1])) {
      output.push('-' + left[oldLine++])
    } else output.push('+' + right[newLine++])
  }
  return output.concat(left.slice(endLeft).map(line => ' ' + line)).map(line => line.replace(/\r?\n$/, ''))
}

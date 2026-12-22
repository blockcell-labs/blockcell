declare module 'prismjs' {
  export type Token = string | {type:string; content:Token | Token[]}
  const Prism: {
    manual:boolean
    languages:Record<string,object>
    tokenize:(source:string,grammar:object)=>Token[]
  }
  export default Prism
}

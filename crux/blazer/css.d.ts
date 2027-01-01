// What esbuild's text loader gives for a .css file, as each component imports its styles.
declare module "*.css" {
  const text: string;
  export default text;
}

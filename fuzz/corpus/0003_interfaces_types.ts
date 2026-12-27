interface User { id: number; name: string; }
type Mapping = Map<string, Array<number>>;
const list: Array<Array<number>> = 1;
const pair: Map<string, Array<number>>= 2;
const triple: Outer<Inner<Array<number>>>= 3;

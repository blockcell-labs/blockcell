import { LineChart, Line, XAxis, YAxis, CartesianGrid, Tooltip, ResponsiveContainer } from 'recharts';

export default function StreamChart({ data }: { data: { time: string; value: number }[] }) {
  return (
    <ResponsiveContainer width="100%" height="100%">
      <LineChart data={data}>
        <CartesianGrid strokeDasharray="3 3" stroke="hsl(217 33% 17%)" />
        <XAxis
          dataKey="time"
          tick={{ fontSize: 10, fill: 'hsl(215 20% 65%)' }}
          interval="preserveStartEnd"
        />
        <YAxis
          tick={{ fontSize: 10, fill: 'hsl(215 20% 65%)' }}
          domain={['auto', 'auto']}
        />
        <Tooltip
          contentStyle={{
            backgroundColor: 'hsl(222 47% 11%)',
            border: '1px solid hsl(217 33% 17%)',
            borderRadius: '8px',
            fontSize: '12px',
          }}
        />
        <Line
          type="monotone"
          dataKey="value"
          stroke="#ea580c"
          strokeWidth={2}
          dot={false}
          activeDot={{ r: 4, fill: '#ea580c' }}
        />
      </LineChart>
    </ResponsiveContainer>
  );
}

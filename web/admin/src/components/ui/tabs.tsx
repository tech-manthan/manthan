// In-page tabs on Radix Tabs (arrow keys, roles and ids handled by Radix).
import * as TabsPrimitive from '@radix-ui/react-tabs';

export const Tabs = TabsPrimitive.Root;
export const TabsContent = TabsPrimitive.Content;

export function TabsList({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <TabsPrimitive.List className="tabs" aria-label={label}>
      {children}
    </TabsPrimitive.List>
  );
}

export const TabsTrigger = TabsPrimitive.Trigger;

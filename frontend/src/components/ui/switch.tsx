import * as React from 'react';

import { cn } from '@/lib/utils';

/** Every on/off choice in the app: a native checkbox drawn as the pill switch and announced as a switch. */
function Switch({ className, ...props }: Omit<React.ComponentProps<'input'>, 'type' | 'role'>) {
  return <input {...props} type="checkbox" role="switch" className={cn('form-check-input', className)} />;
}

export { Switch };

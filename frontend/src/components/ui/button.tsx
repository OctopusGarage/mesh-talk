import * as React from "react";
import { Slot } from "@radix-ui/react-slot";
import { cva, type VariantProps } from "class-variance-authority";
import { cn } from "@/lib/utils";

const buttonVariants = cva(
  "inline-flex items-center justify-center gap-2 whitespace-nowrap rounded-md text-sm font-medium leading-none transition-[color,background-color,border-color,transform,scale] duration-100 ease-out active:duration-75 [&:is(a[href]):not([aria-disabled=true]):active]:opacity-75 disabled:pointer-events-none disabled:opacity-45 [@media(hover:none)]:min-h-11 [&_svg]:pointer-events-none [&_svg]:size-4 [&_svg]:shrink-0",
  {
    variants: {
      variant: {
        default:
          "bg-primary text-primary-foreground hover:bg-primary/90 enabled:active:bg-primary/80",
        destructive:
          "bg-destructive-fill text-destructive-foreground hover:bg-destructive-fill/90 enabled:active:bg-destructive-fill/80",
        outline:
          "border border-input bg-background hover:border-ring/50 hover:bg-accent/40 enabled:active:bg-accent",
        secondary:
          "bg-secondary text-secondary-foreground hover:bg-secondary/80 enabled:active:bg-accent",
        ghost:
          "ghost-action hover:bg-accent hover:text-accent-foreground enabled:active:bg-accent/70",
        link: "text-primary underline-offset-4 hover:underline enabled:active:opacity-70",
      },
      size: {
        default: "h-9 px-3.5 py-2",
        sm: "h-8 px-2.5 text-[13px]",
        lg: "h-10 px-5",
        icon: "h-9 w-9 motion-safe:active:scale-[0.96] [@media(hover:none)]:min-w-11",
      },
    },
    defaultVariants: { variant: "default", size: "default" },
  },
);

export interface ButtonProps
  extends
    React.ButtonHTMLAttributes<HTMLButtonElement>,
    VariantProps<typeof buttonVariants> {
  asChild?: boolean;
}

const Button = React.forwardRef<HTMLButtonElement, ButtonProps>(
  ({ className, variant, size, asChild = false, type, ...props }, ref) => {
    const Comp = asChild ? Slot : "button";
    return (
      <Comp
        className={cn(buttonVariants({ variant, size, className }))}
        type={asChild ? type : (type ?? "button")}
        ref={ref}
        {...props}
      />
    );
  },
);
Button.displayName = "Button";

export { Button, buttonVariants };

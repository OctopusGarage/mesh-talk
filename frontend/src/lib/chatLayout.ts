/** Native profile settings for reading conversations on this device. */
export interface ChatLayout {
  chat_message_side: "left" | "right";
  chat_message_spacing: "comfortable" | "compact";
  chat_text_size: "standard" | "large" | "larger";
}

export const DEFAULT_CHAT_LAYOUT: ChatLayout = {
  chat_message_side: "right",
  chat_message_spacing: "comfortable",
  chat_text_size: "standard",
};

export function readChatLayout(settings: Partial<ChatLayout>): ChatLayout {
  return {
    chat_message_side:
      settings.chat_message_side ?? DEFAULT_CHAT_LAYOUT.chat_message_side,
    chat_message_spacing:
      settings.chat_message_spacing ?? DEFAULT_CHAT_LAYOUT.chat_message_spacing,
    chat_text_size:
      settings.chat_text_size ?? DEFAULT_CHAT_LAYOUT.chat_text_size,
  };
}

export const chatTextClass = {
  standard: "text-[0.875rem]",
  large: "text-[1rem]",
  larger: "text-[1.125rem]",
} satisfies Record<ChatLayout["chat_text_size"], string>;

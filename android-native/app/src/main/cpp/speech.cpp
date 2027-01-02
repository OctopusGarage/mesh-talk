#include <android/asset_manager_jni.h>
#include <jni.h>
#include <whisper.h>

#include <atomic>
#include <cstring>
#include <memory>
#include <string>

namespace {
// The Kotlin worker admits one request at a time. A cancelled request can
// outlive the screen while native code unwinds. Never free it from the UI.
std::atomic<jlong> cancelled{0};

bool abort_request(void * data) {
    return cancelled.load() >= *static_cast<const jlong *>(data);
}

void silent(ggml_log_level, const char *, void *) {}

using Asset = std::unique_ptr<AAsset, decltype(&AAsset_close)>;
using Model = std::unique_ptr<whisper_context, decltype(&whisper_free)>;

Model load(JNIEnv * env, jobject assets) {
    Model model(nullptr, whisper_free);
    auto * manager = AAssetManager_fromJava(env, assets);
    if (!manager) return model;
    Asset file(AAssetManager_open(manager, "speech/tiny.bin", AASSET_MODE_BUFFER), AAsset_close);
    if (!file) return model;
    auto * data = const_cast<void *>(AAsset_getBuffer(file.get()));
    if (!data) return model;
    auto options = whisper_context_default_params();
    options.use_gpu = false;
    model.reset(whisper_init_from_buffer_with_params(data, AAsset_getLength(file.get()), options));
    return model;
}
}

extern "C" JNIEXPORT void JNICALL
Java_org_octopusgarage_meshtalk_SpeechEngine_cancel(JNIEnv *, jobject, jlong ticket) {
    jlong previous = cancelled.load();
    while (previous < ticket && !cancelled.compare_exchange_weak(previous, ticket)) {}
}

extern "C" JNIEXPORT jbyteArray JNICALL
Java_org_octopusgarage_meshtalk_SpeechEngine_recognize(
    JNIEnv * env, jobject, jobject assets, jlong ticket, jfloatArray input, jint count, jstring code
) try {
    if (abort_request(&ticket) || count < 4000 || count > 61 * WHISPER_SAMPLE_RATE ||
        count > env->GetArrayLength(input) || env->GetStringUTFLength(code) > 4) return nullptr;
    char language[5] = {};
    env->GetStringUTFRegion(code, 0, env->GetStringLength(code), language);
    if (env->ExceptionCheck()) return nullptr;
    if (std::strcmp(language, "auto") != 0 && whisper_lang_id(language) < 0) return nullptr;

    // Do not pin the managed heap for inference. The temporary PCM and
    // model belong only to this operation, including all failure paths.
    auto pcm = std::make_unique<float[]>(count);
    env->GetFloatArrayRegion(input, 0, count, pcm.get());
    if (env->ExceptionCheck()) return nullptr;
    whisper_log_set(silent, nullptr);
    auto model = load(env, assets);
    if (!model || abort_request(&ticket)) return nullptr;

    auto options = whisper_full_default_params(WHISPER_SAMPLING_GREEDY);
    options.language = language;
    options.translate = false;
    options.n_threads = 2;
    options.greedy.best_of = 1;
    options.temperature_inc = 0;
    options.no_context = true;
    options.print_progress = false;
    options.print_special = false;
    options.print_realtime = false;
    options.print_timestamps = false;
    options.suppress_nst = true;
    options.abort_callback = abort_request;
    options.abort_callback_user_data = &ticket;
    if (whisper_full(model.get(), options, pcm.get(), count) != 0 || abort_request(&ticket)) {
        return nullptr;
    }

    // Whisper emits UTF-8. NewStringUTF consumes JNI modified UTF-8 and
    // would corrupt supplementary characters. Decode strictly in Kotlin.
    std::string result;
    const int segments = whisper_full_n_segments(model.get());
    for (int i = 0; i < segments; ++i) {
        if (whisper_full_get_segment_no_speech_prob(model.get(), i) > options.no_speech_thold) continue;
        const char * text = whisper_full_get_segment_text(model.get(), i);
        if (!text || result.size() + std::strlen(text) > 4096) return nullptr;
        result += text;
    }
    if (result.empty() || abort_request(&ticket)) return nullptr;
    auto bytes = env->NewByteArray(static_cast<jsize>(result.size()));
    if (bytes) env->SetByteArrayRegion(bytes, 0, static_cast<jsize>(result.size()),
                                      reinterpret_cast<const jbyte *>(result.data()));
    return bytes;
} catch (...) {
    return nullptr;
}

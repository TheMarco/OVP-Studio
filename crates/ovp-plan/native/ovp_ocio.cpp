#include <OpenColorIO/OpenColorIO.h>
#include <cstdio>
#include <memory>
#include <string>
#include <vector>

namespace OCIO = OCIO_NAMESPACE;

struct OvpView {
    OCIO::ConstCPUProcessorRcPtr cpu;
    std::vector<std::string> metadata;
};

template<class F> static bool checked(char *message, size_t capacity, F fn) noexcept {
    try { fn(); return true; }
    catch (const std::exception &e) { std::snprintf(message, capacity, "%s", e.what()); }
    catch (...) { std::snprintf(message, capacity, "OpenColorIO processing failed"); }
    return false;
}

// Every returned string belongs to the processor. Rust copies them before releasing it.
extern "C" OvpView *ovp_ocio_open(const char *path, const char *working, const char *display,
                                const char *view, char *message, size_t capacity) noexcept {
    OvpView *result = nullptr;
    checked(message, capacity, [&] {
        auto config = OCIO::Config::CreateFromFile(path);
        config->validate();
        auto color = config->getColorSpace(*working ? working : OCIO::ROLE_SCENE_LINEAR);
        if (!color) throw std::runtime_error("Missing OCIO working color space or scene_linear role");
        const char *d = *display ? display : config->getDefaultDisplay();
        if (!d || !*d) throw std::runtime_error("Missing OCIO display");
        const char *v = *view ? view : config->getDefaultView(d);
        if (!v || !*v) throw std::runtime_error("Missing OCIO view");
        auto processor = config->getProcessor(color->getName(), d, v, OCIO::TRANSFORM_DIR_FORWARD);
        auto out = std::make_unique<OvpView>();
        out->metadata = {std::to_string(config->getMajorVersion()) + "." +
                         std::to_string(config->getMinorVersion()), *working ? working : color->getName(), d, v};
        const auto dependencies = processor->getProcessorMetadata();
        for (int i=0; i<dependencies->getNumFiles(); ++i)
            out->metadata.emplace_back(config->getCurrentContext()->resolveFileLocation(dependencies->getFile(i)));
        out->cpu = processor->getOptimizedCPUProcessor(OCIO::BIT_DEPTH_UINT16, OCIO::BIT_DEPTH_UINT16,
                                                       OCIO::OPTIMIZATION_DEFAULT);
        result = out.release();
    });
    return result;
}
extern "C" const char *ovp_ocio_metadata(const OvpView *p, size_t field) noexcept {
    return field < p->metadata.size() ? p->metadata[field].c_str() : nullptr;
}
extern "C" void ovp_ocio_release(OvpView *p) noexcept { delete p; }
extern "C" bool ovp_ocio_render(const OvpView *p, void *bytes, unsigned width, unsigned height,
                                char *message, size_t capacity) noexcept {
    return checked(message, capacity, [&] {
        OCIO::PackedImageDesc image(bytes, width, height, 4, OCIO::BIT_DEPTH_UINT16, 2, 8, 8LL*width);
        p->cpu->apply(image);
    });
}

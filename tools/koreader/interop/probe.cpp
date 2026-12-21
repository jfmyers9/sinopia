// Host-only probe for the pinned KOReader crengine and The Tide Clock.
// Inputs are trusted ASCII XPointers. Sample text nodes have no tabs or newlines.
#include "lvdocview.h"
#include <iostream>
#include <stdexcept>
#include <string>

static void describe(ldomXPointer xp) {
    if (xp.isNull() || !xp.getNode()->isText())
        throw std::runtime_error("expected a text position");
    auto text = xp.getNode()->getText();
    int at = xp.getOffset();
    if (at < 0 || at >= text.length())
        throw std::runtime_error("expected a character start");
    std::cout << UnicodeToUtf8(xp.toString()).c_str() << '\t'
              << UnicodeToUtf8(text.substr(at, 28)).c_str();
}

static int probe(int dom, int size) {
    LVDocView view(-1, true);
    view.setViewMode(DVM_PAGES, 1);
    view.Resize(340, 420);
    view.setPageHeaderInfo(0);
    view.setShowCover(false);
    view.setDefaultFontFace(lString8("Liberation Serif"));
    view.setFontSize(size);
    view.setStyleSheet(lString8("body {display:block} DocFragment {display:block; "
                                "page-break-before:always} h1 {display:block} p {display:block}"));
    CRPropRef props = LVCreatePropsContainer();
    props->setInt(PROP_REQUESTED_DOM_VERSION, dom);
    view.propsApply(props);
    if (!view.LoadDocument("the-tide-clock.epub"))
        return 3;
    view.Render();
    auto doc = view.getDocument();
    std::cout << gDOMVersionCurrent << '\t' << doc->getDOMVersionRequested() << '\t'
              << view.getFontSize() << '\t' << view.getPageCount() << '\n';

    // Observe page starts before passing in any predicted pointers.
    for (int i = 0; i < view.getPageCount(); ++i) {
        view.goToPage(i);
        std::cout << view.getCurPage() << '\t';
        describe(view.getBookmark());
        std::cout << '\n';
    }
    std::string pointer;
    while (std::getline(std::cin, pointer)) {
        auto xp = doc->createXPointer(lString32(pointer.c_str()));
        describe(xp);
        // Match koreader-base/cre.cpp gotoXPointer, including the immediate SetPos.
        view.goToBookmark(xp);
        view.SetPos(xp.toPoint().y);
        std::cout << '\t' << view.getCurPage() << '\t';
        describe(view.getBookmark());
        std::cout << '\n';
    }
    return 0;
}

int main(int argc, char **argv) {
    if (argc != 3)
        return 1;
    InitFontManager(lString8());
    if (!fontMan->RegisterFont(lString8("LiberationSerif-Regular.ttf")))
        return 2;
    int result = probe(std::stoi(argv[1]), std::stoi(argv[2]));
    HyphMan::uninit();
    ShutdownFontManager();
    return result;
}

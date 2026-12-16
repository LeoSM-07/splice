// UI tests used for visual verification (screenshots written to SPLICE_SHOT_DIR), the
// scripted scroll performance runs (driven under `xctrace record`), transitions and playback.
// Launch env: SPLICE_TEST_SERVER / SPLICE_TEST_USER / SPLICE_TEST_PASS select the server
// (defaults to the dev fixture on 127.0.0.1:18142); SPLICE_TEST_ENV adds app launch env
// entries ("KEY=VALUE;KEY2=VALUE2").

import XCTest

final class SpliceAppUITests: XCTestCase {
    private var app: XCUIApplication!
    private let env = ProcessInfo.processInfo.environment

    override func setUpWithError() throws {
        continueAfterFailure = false
        app = XCUIApplication()
        let server = env["SPLICE_TEST_SERVER"] ?? "http://127.0.0.1:18142"
        app.launchEnvironment["SPLICE_E2E_AUTO_SIGNIN"] = "1"
        app.launchEnvironment["SPLICE_E2E_SERVER"] = server
        app.launchEnvironment["SPLICE_E2E_USER"] = env["SPLICE_TEST_USER"] ?? "demo"
        app.launchEnvironment["SPLICE_E2E_PASS"] = env["SPLICE_TEST_PASS"] ?? "demo"
        if let extra = env["SPLICE_TEST_ENV"] {
            for pair in extra.split(separator: ";") {
                let parts = pair.split(separator: "=", maxSplits: 1).map(String.init)
                if parts.count == 2 { app.launchEnvironment[parts[0]] = parts[1] }
            }
        }
        app.launch()
    }

    // MARK: Helpers

    private func shot(_ name: String) {
        let dir = env["SPLICE_SHOT_DIR"] ?? "/private/tmp/splice-ios-native-shots"
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        let data = XCUIScreen.main.screenshot().pngRepresentation
        try? data.write(to: URL(fileURLWithPath: "\(dir)/\(name).png"))
    }

    private func tab(_ title: String, id: String) -> XCUIElement {
        let byId = app.tabBars.buttons[id]
        if byId.exists { return byId }
        return app.tabBars.buttons[title]
    }

    private func waitHome(timeout: TimeInterval = 20) {
        let cell = app.collectionViews["home.collection"].cells.firstMatch
        XCTAssertTrue(cell.waitForExistence(timeout: timeout), "Home cells did not load")
    }

    private func cell(_ id: String, in collection: String = "library.collection") -> XCUIElement {
        app.collectionViews[collection].cells.matching(identifier: "card.\(id)").firstMatch
    }

    private func tapCell(_ element: XCUIElement, maxSwipes: Int = 8) {
        var swipes = 0
        while !element.isHittable && swipes < maxSwipes {
            app.swipeUp(velocity: .slow)
            swipes += 1
        }
        XCTAssertTrue(element.waitForExistence(timeout: 10), "cell not found")
        element.tap()
    }

    // MARK: Screens

    func testTabsAndScreens() {
        waitHome()
        sleep(4)
        shot("02-home")

        tab("Movies", id: "tab.movies").tap()
        let moviesCell = app.collectionViews["library.collection"].cells.firstMatch
        XCTAssertTrue(moviesCell.waitForExistence(timeout: 15), "Movies did not load")
        sleep(4)
        shot("03-movies")

        tab("Shows", id: "tab.shows").tap()
        let showsCell = app.collectionViews["library.collection"].cells.firstMatch
        XCTAssertTrue(showsCell.waitForExistence(timeout: 15), "Shows did not load")
        sleep(4)
        shot("04-shows")

        tab("Search", id: "tab.search").tap()
        let field = app.searchFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 10), "search field missing")
        field.tap()
        field.typeText("the")
        sleep(4)
        shot("05-search")
        // Open a search result's detail page.
        let result = app.collectionViews["search.collection"].cells.firstMatch
        if result.waitForExistence(timeout: 10) {
            result.tap()
            sleep(4)
            shot("06-detail-from-search")
            app.navigationBars.buttons.element(boundBy: 0).tap()
            sleep(1)
        }

        // Show detail (seasons + episodes).
        tab("Shows", id: "tab.shows").tap()
        let severance = cell("s1")
        if severance.waitForExistence(timeout: 8) {
            tapCell(severance)
        } else {
            app.collectionViews["library.collection"].cells.firstMatch.tap()
        }
        let episode = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'episode.'")).firstMatch
        XCTAssertTrue(episode.waitForExistence(timeout: 15), "episodes did not load")
        sleep(4)
        shot("07-show-detail")
        episode.swipeUp()
        sleep(1)
        shot("08-show-detail-episodes")
    }

    func testSignInScreen() {
        app.terminate()
        // Fresh install state: clear the saved sign-in by launching without the test env.
        app.launchEnvironment.removeValue(forKey: "SPLICE_E2E_AUTO_SIGNIN")
        app.launchEnvironment["SPLICE_E2E_SERVER"] = "http://127.0.0.1:18142"
        app.launchEnvironment["SPLICE_E2E_USER"] = "demo"
        app.launchEnvironment["SPLICE_E2E_PASS"] = "demo"
        // Delete the app's saved profiles by using a separate container is not possible from
        // here; instead this test documents the sign-in screen only when signed out.
        app.launch()
        sleep(2)
        if app.textFields["Server URL"].waitForExistence(timeout: 5) {
            shot("01-signin")
        }
    }

    // MARK: Movie detail + shared-element transition

    func testMovieDetailAndTransition() {
        waitHome()
        sleep(4)
        let movie = cell("m1", in: "home.collection")
        XCTAssertTrue(movie.waitForExistence(timeout: 10), "Continue Watching movie m1 missing")
        shot("10-transition-source")
        movie.tap()
        // Capture frames while the slow zoom runs (SPLICE_TEST_ENV=SPLICE_E2E_SLOW_ZOOM=2.4).
        for index in 0..<7 {
            shot(String(format: "11-zoom-push-%02d", index))
        }
        sleep(3)
        shot("12-detail-movie")
        sleep(1)
    }

    func testZoomSlowFrames() {
        waitHome()
        sleep(3)
        let movie = cell("m1", in: "home.collection")
        XCTAssertTrue(movie.waitForExistence(timeout: 10))
        movie.tap()
        for index in 0..<8 {
            shot(String(format: "11-zoom-push-%02d", index))
        }
        sleep(3)
        shot("12-detail-movie")
        // Back (non-interactive pop, also slow) → capture return frames.
        app.navigationBars.buttons.element(boundBy: 0).tap()
        for index in 0..<8 {
            shot(String(format: "13-zoom-pop-%02d", index))
        }
        sleep(3)
        shot("14-back-home")
    }

    func testInteractiveBackSwipe() {
        waitHome()
        sleep(3)
        let movie = cell("m1", in: "home.collection")
        XCTAssertTrue(movie.waitForExistence(timeout: 10))
        movie.tap()
        sleep(3)
        let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.01, dy: 0.5))
        let end = app.coordinate(withNormalizedOffset: CGVector(dx: 0.75, dy: 0.5))
        start.press(forDuration: 0.05, thenDragTo: end)
        sleep(2)
        XCTAssertTrue(cell("m1", in: "home.collection").waitForExistence(timeout: 6), "interactive swipe-back did not return to Home")
        shot("15-after-interactive-back")
    }

    // MARK: Search tab typing

    func testSearch() {
        waitHome()
        tab("Search", id: "tab.search").tap()
        let field = app.searchFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        field.tap()
        field.typeText("good")
        sleep(3)
        shot("05-search-episode")
        let cells = app.collectionViews["search.collection"].cells
        XCTAssertGreaterThan(cells.count, 0, "search returned no results")
    }

    // MARK: Playback (fixture only; reports write progress to the dev server)

    func testPlaybackFlow() {
        waitHome()
        tab("Shows", id: "tab.shows").tap()
        let severance = cell("s1")
        XCTAssertTrue(severance.waitForExistence(timeout: 15), "Severance card missing")
        tapCell(severance)
        let episode = app.buttons["episode.s1-1-1"]
        XCTAssertTrue(episode.waitForExistence(timeout: 15), "episode row missing")
        // Start from the beginning so the recap/intro segments are ahead of us.
        app.buttons["detail.startOver"].tap()
        sleep(5)
        shot("20-player-start")
        let skip = app.buttons["player.skip"]
        XCTAssertTrue(skip.waitForExistence(timeout: 12), "Skip prompt did not appear")
        shot("21-player-skip-prompt")
        skip.tap()
        sleep(4)
        // The intro starts at 20 s; wait for "Skip Intro" to replace the first pill.
        let intro = app.buttons["player.skip"]
        let predicate = NSPredicate(format: "label CONTAINS[c] 'Intro'")
        let exp = expectation(for: predicate, evaluatedWith: intro)
        wait(for: [exp], timeout: 20)
        shot("22-player-skip-intro")
        intro.tap()
        sleep(3)
        shot("23-player-playing")
        // Scrub near the end to reach the credits/Up Next segment.
        let player = app.otherElements["Video"]
        if player.exists { player.tap() } else { app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap() }
        sleep(1)
        let slider = app.sliders.firstMatch
        if slider.waitForExistence(timeout: 4) {
            slider.adjust(toNormalizedSliderPosition: 0.93)
            sleep(3)
            shot("24-player-credits")
        }
        app.buttons["player.close"].tap()
        sleep(2)
        XCTAssertTrue(app.buttons["detail.play"].waitForExistence(timeout: 5), "player did not dismiss")
    }

    // MARK: Scripted scrolling (for xctrace / Instruments)

    func testScriptedScrollMovies() {
        waitHome()
        tab("Movies", id: "tab.movies").tap()
        let collection = app.collectionViews["library.collection"]
        XCTAssertTrue(collection.cells.firstMatch.waitForExistence(timeout: 20))
        sleep(3)
        let delay = Double(env["SPLICE_SCROLL_DELAY"] ?? "0") ?? 0
        if delay > 0 { sleep(UInt32(delay)) }
        for _ in 0..<10 {
            app.swipeUp(velocity: .fast)
        }
        for _ in 0..<10 {
            app.swipeDown(velocity: .fast)
        }
    }

    func testScriptedScrollHome() {
        waitHome()
        sleep(3)
        let delay = Double(env["SPLICE_SCROLL_DELAY"] ?? "0") ?? 0
        if delay > 0 { sleep(UInt32(delay)) }
        let collection = app.collectionViews["home.collection"]
        for _ in 0..<8 {
            // Horizontal shelf scroll on the first visible row, then vertical page scroll.
            let shelf = collection.cells.firstMatch
            let start = shelf.coordinate(withNormalizedOffset: CGVector(dx: 0.8, dy: 0.4))
            let end = shelf.coordinate(withNormalizedOffset: CGVector(dx: 0.1, dy: 0.4))
            start.press(forDuration: 0.02, thenDragTo: end)
            sleep(1)
        }
        for _ in 0..<6 {
            app.swipeUp(velocity: .fast)
        }
        for _ in 0..<6 {
            app.swipeDown(velocity: .fast)
        }
    }
}
